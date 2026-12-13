use std::path::Path;

use axum::extract::{Path as AxumPath, Query, State};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use mai_core::ports::PortError;
use mai_db::fts::FtsIndexer;

use crate::middleware::{Redactor, RequireAdminAuth};
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct AttachFileRequest {
    pub edition_id: i64,
    pub file_id: Option<i64>,
    pub path: Option<String>,
}

#[derive(Serialize)]
pub struct AttachFileResponse {
    pub file_id: i64,
    pub edition_id: i64,
    pub path: String,
}

#[derive(Deserialize)]
pub struct DeleteFileQuery {
    #[serde(default)]
    pub delete_disk: bool,
}

#[derive(Serialize)]
pub struct DeleteFileResponse {
    pub status: &'static str,
    pub file_id: i64,
    pub edition_id: Option<i64>,
    pub deleted_disk: bool,
    pub disk_errors: Vec<String>,
}

/// Preserves Python DB-lookup-only semantics (`src/mai/api/routes/files.py:61-67`).
pub async fn attach_file(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Json(body): Json<AttachFileRequest>,
) -> Result<Json<AttachFileResponse>, ApiError> {
    if body.edition_id <= 0
        || (body.file_id.is_none() && body.path.as_deref().unwrap_or("").trim().is_empty())
    {
        return Err(ApiError::unprocessable(
            "Informe edition_id e file_id ou path",
        ));
    }

    let pool = state.pool.clone();
    let (file_id, path) =
        tokio::task::spawn_blocking(move || -> Result<(i64, String), ApiError> {
            pool.write_immediate(|conn| {
                let edition_exists: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM edition WHERE id = ?1",
                        params![body.edition_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                if edition_exists.is_none() {
                    return Err(PortError::NotFound("Edição não encontrada".to_string()));
                }

                let file_row: Option<(i64, Option<i64>, String)> = if let Some(fid) = body.file_id {
                    conn.query_row(
                        "SELECT id, edition_id, path FROM file WHERE id = ?1 LIMIT 1",
                        params![fid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(|e| PortError::Storage(e.to_string()))?
                } else if let Some(ref p) = body.path {
                    conn.query_row(
                        "SELECT id, edition_id, path FROM file WHERE path = ?1 LIMIT 1",
                        params![p],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(|e| PortError::Storage(e.to_string()))?
                } else {
                    None
                };

                let Some((fid, prev_ed, fpath)) = file_row else {
                    return Err(PortError::NotFound("Arquivo não encontrado".to_string()));
                };

                conn.execute(
                    "UPDATE file SET edition_id = ?1, last_seen = CURRENT_TIMESTAMP WHERE id = ?2",
                    params![body.edition_id, fid],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;

                FtsIndexer::upsert_for_edition_tx(conn, body.edition_id)?;
                if let Some(prev) = prev_ed {
                    if prev != body.edition_id {
                        FtsIndexer::upsert_for_edition_tx(conn, prev)?;
                    }
                }
                Ok((fid, fpath))
            })
            .map_err(ApiError::from)
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok(Json(AttachFileResponse {
        file_id,
        edition_id: body.edition_id,
        path: redactor.path_str(&path),
    }))
}

pub async fn delete_file(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    AxumPath(file_id): AxumPath<i64>,
    Query(q): Query<DeleteFileQuery>,
) -> Result<Json<DeleteFileResponse>, ApiError> {
    let pool = state.pool.clone();
    let roots = state.cfg.delete_disk_roots();
    let op_lock = state.op_lock.clone();
    let delete_disk = q.delete_disk;
    // S-B: the catalogue commit and the physical unlink run under the same operation lock; the
    // candidate is bound to the removed row (path + catalogue SHA-256 of THIS row).
    let (edition_id, results) = tokio::task::spawn_blocking(move || {
        mai_runtime::disk_delete::delete_catalogued_locked(
            &op_lock,
            &roots,
            delete_disk,
            || -> Result<(Option<i64>, Vec<mai_runtime::disk_delete::DeleteCandidate>), ApiError> {
                pool.write_immediate(|conn| {
                    remove_file_tx(conn, file_id)
                })
                .map_err(ApiError::from)
            },
        )
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    let (cnt, disk_errors) = crate::routes::books::report_disk_results(results, &redactor);
    Ok(Json(DeleteFileResponse {
        status: "deleted",
        file_id,
        edition_id,
        deleted_disk: cnt > 0,
        disk_errors,
    }))
}

fn remove_file_tx(
    conn: &rusqlite::Connection, file_id: i64,
) -> Result<(Option<i64>, Vec<mai_runtime::disk_delete::DeleteCandidate>), PortError> {
    let row: Option<(Option<i64>, String, Option<String>, bool)> = conn
        .query_row(
            "SELECT edition_id, path, sha256,
                    EXISTS (SELECT 1 FROM file_origin WHERE file_id = file.id AND kind = 'linked')
             FROM file WHERE id = ?1",
            params![file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let Some((ed_id, path, sha, linked)) = row else {
        return Err(PortError::NotFound("Arquivo não encontrado".to_string()));
    };
    conn.execute("DELETE FROM file WHERE id = ?1", params![file_id])
        .map_err(|e| PortError::Storage(e.to_string()))?;
    if let Some(eid) = ed_id {
        FtsIndexer::upsert_for_edition_tx(conn, eid)?;
    }
    let candidates = if linked || Path::new(&path).as_os_str().is_empty() {
        Vec::new()
    } else {
        vec![mai_runtime::disk_delete::DeleteCandidate { path, sha256: sha }]
    };
    Ok((ed_id, candidates))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_original_is_never_a_disk_delete_candidate() {
        use mai_runtime::catalog::{open, OpenRequest};
        let temp = tempfile::tempdir().unwrap();
        let catalog = open(&OpenRequest {
            db_path: temp.path().canonicalize().unwrap().join("catalog.db"),
            create: true,
            ..Default::default()
        }).unwrap();
        catalog.pool.write_immediate(|db| {
            db.execute_batch("INSERT INTO work(id,title) VALUES (1,'Teste');
                INSERT INTO edition(id,work_id,title) VALUES(1,1,'Teste')").unwrap();
            mai_db::article::link_original_tx(db, 1, "/original.pdf", 42, "sha").unwrap();
            let id = db.last_insert_rowid();
            let (edition, candidates) = remove_file_tx(db, id).unwrap();
            assert_eq!(edition, Some(1));
            assert!(candidates.is_empty());
            mai_db::article::attach_pdf_tx(db, 1, "/copia.pdf", 42, "sha").unwrap();
            let (_, candidates) = remove_file_tx(db, db.last_insert_rowid()).unwrap();
            assert_eq!(candidates.len(), 1);
            Ok(())
        }).unwrap();
    }
}
