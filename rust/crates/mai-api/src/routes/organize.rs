use std::path::PathBuf;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use mai_core::ports::OrganizeStore;
use mai_db::organize::SqliteOrganizeStore;
use mai_runtime::organizer::{apply_manifest, preview_manifest, rollback_manifest};
use mai_runtime::queue::{TASK_KIND_ORGANIZE_APPLY, TASK_KIND_ORGANIZE_ROLLBACK};

use crate::middleware::{Redactor, RequireAdminAuth};
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct OrganizePreviewIn {
    pub root: Option<String>,
    pub template: Option<String>,
    pub edition_ids: Option<Vec<i64>>,
}

#[derive(Serialize)]
pub struct OrganizeOpOut {
    pub id: i64,
    pub edition_id: i64,
    pub src_path: String,
    pub dst_path: String,
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Serialize)]
pub struct OrganizePreviewOut {
    pub manifest_id: i64,
    pub summary: serde_json::Value,
    pub ops: Vec<OrganizeOpOut>,
}

#[derive(Deserialize)]
pub struct OrganizeApplyIn {
    pub statuses: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct EnqueueQuery {
    #[serde(default = "default_true")]
    pub enqueue: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct DetailQuery {
    pub status: Option<String>,
    #[serde(default = "default_detail_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

fn default_detail_limit() -> usize {
    100
}

pub async fn preview(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Json(body): Json<OrganizePreviewIn>,
) -> Result<Json<OrganizePreviewOut>, ApiError> {
    let root = match body.root {
        Some(r) => PathBuf::from(r),
        None => state
            .cfg
            .organizer_roots
            .first()
            .cloned()
            .or_else(|| state.cfg.library_dir.clone())
            .ok_or_else(|| ApiError::forbidden("Nenhuma raiz de organizador configurada"))?,
    };
    let template = body
        .template
        .unwrap_or_else(|| state.cfg.organizer_template.clone());
    let edition_ids = body.edition_ids;

    let pool = state.pool.clone();
    let roots = state.roots.clone();

    let (manifest, ops, summary) = tokio::task::spawn_blocking(move || {
        preview_manifest(
            &pool,
            &roots,
            &root,
            Some(&template),
            edition_ids.as_deref(),
        )
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    let op_items: Vec<OrganizeOpOut> = ops
        .into_iter()
        .take(100)
        .map(|op| OrganizeOpOut {
            id: op.id,
            edition_id: op.edition_id,
            src_path: redactor.path_str(&op.src_path),
            dst_path: redactor.path_str(&op.dst_path),
            status: op.status,
            reason: op.reason,
        })
        .collect();

    Ok(Json(OrganizePreviewOut {
        manifest_id: manifest.id,
        summary: json!({
            "planned": summary.planned,
            "skipped": summary.skipped,
        }),
        ops: op_items,
    }))
}

pub async fn apply(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    AxumPath(manifest_id): AxumPath<i64>,
    Query(q): Query<EnqueueQuery>,
    body: Option<Json<OrganizeApplyIn>>,
) -> Result<impl IntoResponse, ApiError> {
    let statuses = body.and_then(|b| b.0.statuses);

    if q.enqueue {
        let pool = state.pool.clone();
        let exists = tokio::task::spawn_blocking(move || {
            SqliteOrganizeStore::new(&pool)
                .get_manifest(manifest_id)
                .map(|m| m.is_some())
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))?
        .map_err(ApiError::from)?;

        if !exists {
            return Err(ApiError::not_found("Manifesto não encontrado"));
        }

        let payload = json!({
            "manifest_id": manifest_id,
            "statuses": statuses,
        })
        .to_string();
        let queue = state.task_queue.clone();
        let task = tokio::task::spawn_blocking(move || {
            queue.enqueue(TASK_KIND_ORGANIZE_APPLY, Some(&payload))
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))?
        .map_err(ApiError::from)?;

        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({
                "manifest_id": manifest_id,
                "status": "queued",
                "task_id": task.id
            })),
        )
            .into_response());
    }

    let pool = state.pool.clone();
    let roots = state.roots.clone();
    let op_lock = state.op_lock.clone();
    let watcher = state.watcher.clone();

    let (summary, final_status) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let status_refs: Option<Vec<&str>> = statuses
            .as_ref()
            .map(|v| v.iter().map(String::as_str).collect());
        let summary = apply_manifest(
            &pool,
            &roots,
            &op_lock,
            watcher.as_ref(),
            manifest_id,
            status_refs.as_deref(),
        )
        .map_err(ApiError::from)?;
        let st = SqliteOrganizeStore::new(&pool)
            .get_manifest(manifest_id)
            .map_err(ApiError::from)?
            .map(|(m, _)| m.status)
            .unwrap_or_else(|| "applied".to_string());
        Ok((summary, st))
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok((
        StatusCode::OK,
        Json(json!({
            "manifest_id": manifest_id,
            "status": final_status,
            "summary": {
                "done": summary.done,
                "failed": summary.failed,
                "skipped": summary.skipped,
            }
        })),
    )
        .into_response())
}

pub async fn rollback(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    AxumPath(manifest_id): AxumPath<i64>,
    Query(q): Query<EnqueueQuery>,
) -> Result<impl IntoResponse, ApiError> {
    if q.enqueue {
        let pool = state.pool.clone();
        let exists = tokio::task::spawn_blocking(move || {
            SqliteOrganizeStore::new(&pool)
                .get_manifest(manifest_id)
                .map(|m| m.is_some())
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))?
        .map_err(ApiError::from)?;

        if !exists {
            return Err(ApiError::not_found("Manifesto não encontrado"));
        }

        let payload = json!({ "manifest_id": manifest_id }).to_string();
        let queue = state.task_queue.clone();
        let task = tokio::task::spawn_blocking(move || {
            queue.enqueue(TASK_KIND_ORGANIZE_ROLLBACK, Some(&payload))
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))?
        .map_err(ApiError::from)?;

        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({
                "manifest_id": manifest_id,
                "status": "queued",
                "task_id": task.id
            })),
        )
            .into_response());
    }

    let pool = state.pool.clone();
    let roots = state.roots.clone();
    let op_lock = state.op_lock.clone();
    let watcher = state.watcher.clone();

    let (summary, final_status) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let summary = rollback_manifest(&pool, &roots, &op_lock, watcher.as_ref(), manifest_id)
            .map_err(ApiError::from)?;
        let st = SqliteOrganizeStore::new(&pool)
            .get_manifest(manifest_id)
            .map_err(ApiError::from)?
            .map(|(m, _)| m.status)
            .unwrap_or_else(|| "rolled_back".to_string());
        Ok((summary, st))
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok((
        StatusCode::OK,
        Json(json!({
            "manifest_id": manifest_id,
            "status": final_status,
            "summary": {
                "reverted": summary.reverted,
                "failed": summary.failed,
            }
        })),
    )
        .into_response())
}

pub async fn detail(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    AxumPath(manifest_id): AxumPath<i64>,
    Query(q): Query<DetailQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let pool = state.pool.clone();
    let (manifest, ops) = tokio::task::spawn_blocking(move || {
        SqliteOrganizeStore::new(&pool).get_manifest(manifest_id)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::not_found("Manifesto não encontrado"))?;

    let mut summary_map = serde_json::Map::new();
    for op in &ops {
        let c = summary_map
            .entry(op.status.clone())
            .or_insert_with(|| json!(0));
        if let Some(n) = c.as_i64() {
            *c = json!(n + 1);
        }
    }

    let filtered: Vec<OrganizeOpOut> = ops
        .into_iter()
        .filter(|op| q.status.as_deref().is_none_or(|s| op.status == s))
        .skip(q.offset)
        .take(q.limit)
        .map(|op| OrganizeOpOut {
            id: op.id,
            edition_id: op.edition_id,
            src_path: redactor.path_str(&op.src_path),
            dst_path: redactor.path_str(&op.dst_path),
            status: op.status,
            reason: op.reason,
        })
        .collect();

    Ok(Json(json!({
        "manifest_id": manifest.id,
        "status": manifest.status,
        "template": manifest.template,
        "root": redactor.dir_str(&manifest.root),
        "summary": serde_json::Value::Object(summary_map),
        "ops": filtered,
    })))
}
