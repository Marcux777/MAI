use std::collections::HashMap;

use mai_core::domain::{OrganizeManifestRecord, OrganizeOpRecord};
use mai_core::ports::{OrganizeStore, PortError};
use rusqlite::{params, params_from_iter, OptionalExtension};

use crate::fts::FtsIndexer;
use crate::pool::DbPool;
use crate::time::{normalize_timestamp_opt, now_utc_sqlite};

#[derive(Debug, Clone)]
pub struct PreviewFileRow {
    pub file_id: i64,
    pub edition_id: i64,
    pub path: String,
    pub ext: Option<String>,
    pub sha256: Option<String>,
    pub edition_title: Option<String>,
    pub work_title: Option<String>,
    pub pub_year: Option<i32>,
    pub edition_format: Option<String>,
    pub authors: Vec<String>,
    pub identifiers: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct NewOrganizeOp {
    pub edition_id: i64,
    pub src_path: String,
    pub dst_path: String,
    pub reason: Option<String>,
    pub status: String,
    pub src_sha256: Option<String>,
}

/// Operações de um manifesto por estado. Só leitura, para a barra de progresso da tela.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpStatusCounts {
    pub planned: i64,
    pub moving: i64,
    pub done: i64,
    pub failed: i64,
    pub skipped: i64,
    pub reverted: i64,
    pub rolling_back: i64,
}

/// Uma linha da lista "Organizações feitas".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestHistoryRow {
    pub record: OrganizeManifestRecord,
    pub done: i64,
    pub failed: i64,
}

pub struct SqliteOrganizeStore<'a> {
    pool: &'a DbPool,
}

impl<'a> SqliteOrganizeStore<'a> {
    pub fn new(pool: &'a DbPool) -> Self {
        Self { pool }
    }

    pub fn create_manifest_with_ops(
        &self,
        template: &str,
        root: &str,
        ops: &[NewOrganizeOp],
    ) -> Result<(OrganizeManifestRecord, Vec<OrganizeOpRecord>), PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            conn.execute(
                "INSERT INTO organize_manifest(created_at, template, root, status)
                 VALUES (?1, ?2, ?3, 'preview')",
                params![&now, template, root],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            let manifest_id = conn.last_insert_rowid();

            for op in ops {
                conn.execute(
                    "INSERT INTO organize_op(manifest_id, edition_id, src_path, dst_path, reason, status, src_sha256)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        manifest_id,
                        op.edition_id,
                        &op.src_path,
                        &op.dst_path,
                        op.reason.as_deref(),
                        &op.status,
                        op.src_sha256.as_deref(),
                    ],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            }

            read_manifest_conn(conn, manifest_id)?
                .ok_or_else(|| PortError::Storage("failed to reload created manifest".to_string()))
        })
    }

    pub fn list_manifests_by_status(
        &self,
        statuses: &[&str],
    ) -> Result<Vec<OrganizeManifestRecord>, PortError> {
        if statuses.is_empty() {
            return Ok(Vec::new());
        }
        self.pool.read(|conn| {
            let ph = vec!["?"; statuses.len()].join(", ");
            let sql = format!(
                "SELECT id, created_at, template, root, status, watcher_state, notes
                 FROM organize_manifest WHERE status IN ({ph}) ORDER BY id ASC"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params_from_iter(statuses.iter()), map_manifest_row)
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(rows)
        })
    }

    /// Contagem das operações do manifesto por estado.
    pub fn op_status_counts(&self, manifest_id: i64) -> Result<OpStatusCounts, PortError> {
        self.pool.read(|conn| {
            let mut stmt = conn
                .prepare("SELECT status, COUNT(*) FROM organize_op WHERE manifest_id = ?1 GROUP BY status")
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params![manifest_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let mut counts = OpStatusCounts::default();
            for (status, n) in rows {
                match status.as_str() {
                    "planned" => counts.planned = n,
                    "moving" => counts.moving = n,
                    "done" => counts.done = n,
                    "failed" => counts.failed = n,
                    "skipped" => counts.skipped = n,
                    "reverted" => counts.reverted = n,
                    "rolling_back" => counts.rolling_back = n,
                    _ => {}
                }
            }
            Ok(counts)
        })
    }

    /// Os últimos manifestos nos estados pedidos, do mais novo ao mais antigo.
    pub fn recent_manifests(&self, statuses: &[&str], limit: usize) -> Result<Vec<ManifestHistoryRow>, PortError> {
        if statuses.is_empty() {
            return Ok(Vec::new());
        }
        self.pool.read(|conn| {
            let ph = vec!["?"; statuses.len()].join(", ");
            let sql = format!(
                "SELECT m.id, m.created_at, m.template, m.root, m.status, m.watcher_state, m.notes,
                        (SELECT COUNT(*) FROM organize_op o WHERE o.manifest_id = m.id AND o.status = 'done'),
                        (SELECT COUNT(*) FROM organize_op o WHERE o.manifest_id = m.id AND o.status = 'failed')
                 FROM organize_manifest m WHERE m.status IN ({ph}) ORDER BY m.id DESC LIMIT {limit}"
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| PortError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params_from_iter(statuses.iter()), |r| {
                    Ok(ManifestHistoryRow { record: map_manifest_row(r)?, done: r.get(7)?, failed: r.get(8)? })
                })
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(rows)
        })
    }

    pub fn set_manifest_status(
        &self,
        manifest_id: i64,
        status: &str,
        watcher_state: Option<&str>,
    ) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            if let Some(ws) = watcher_state {
                conn.execute(
                    "UPDATE organize_manifest SET status = ?1, watcher_state = ?2 WHERE id = ?3",
                    params![status, ws, manifest_id],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            } else {
                conn.execute(
                    "UPDATE organize_manifest SET status = ?1 WHERE id = ?2",
                    params![status, manifest_id],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }

    pub fn mark_op_moving(
        &self,
        op_id: i64,
        displaced_file_id: Option<i64>,
        displaced_keep_path: Option<&str>,
    ) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op
                 SET status = 'moving',
                     error = NULL,
                     displaced_file_id = ?1,
                     displaced_keep_path = ?2
                 WHERE id = ?3",
                params![displaced_file_id, displaced_keep_path, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn mark_op_rolling_back(&self, op_id: i64) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op SET status = 'rolling_back', error = NULL WHERE id = ?1",
                params![op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn set_op_staging_tmp_path(&self, op_id: i64, tmp_path: &str) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op
                 SET staging_tmp_path = ?1, staging_tmp_dev = NULL, staging_tmp_ino = NULL
                 WHERE id = ?2",
                params![tmp_path, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn set_op_staging_tmp_identity(
        &self,
        op_id: i64,
        dev: i64,
        ino: i64,
    ) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op SET staging_tmp_dev = ?1, staging_tmp_ino = ?2 WHERE id = ?3",
                params![dev, ino, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn clear_op_staging_tmp(&self, op_id: i64) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op
                 SET staging_tmp_path = NULL, staging_tmp_dev = NULL, staging_tmp_ino = NULL
                 WHERE id = ?1",
                params![op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn commit_displaced_db(&self, file_id: i64, keep_path: &str) -> Result<(), PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE file SET path = ?1, last_seen = ?2 WHERE id = ?3",
                params![keep_path, &now, file_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn commit_op_done(
        &self,
        op_id: i64,
        edition_id: i64,
        src_path: &str,
        dst_path: &str,
        dst_sha256: &str,
    ) -> Result<(), PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            let file_id = find_edition_file_id(conn, edition_id, src_path)?;
            if let Some(fid) = file_id {
                conn.execute(
                    "UPDATE file SET path = ?1, last_seen = ?2 WHERE id = ?3",
                    params![dst_path, &now, fid],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            }
            conn.execute(
                "UPDATE organize_op
                 SET status = 'done',
                     reason = NULL,
                     error = NULL,
                     dst_sha256 = ?1,
                     staging_tmp_path = NULL,
                     staging_tmp_dev = NULL,
                     staging_tmp_ino = NULL
                 WHERE id = ?2",
                params![dst_sha256, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
            Ok(())
        })
    }

    /// Atomic single-transaction `CommitOpReverted` updating both the primary edition's
    /// `file.path` (-> `src_path`), the displaced file's `file.path` (-> `dst_path`),
    /// and `organize_op.status = 'reverted'`, respecting `UNIQUE(file.path)`.
    pub fn commit_op_reverted(
        &self,
        op_id: i64,
        edition_id: i64,
        src_path: &str,
        dst_path: &str,
        displaced_file_id: Option<i64>,
    ) -> Result<(), PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            // Update primary edition file from dst_path -> src_path FIRST so dst_path is freed
            // for displaced_file_id without violating UNIQUE(file.path).
            let primary_fid = find_edition_file_id(conn, edition_id, dst_path)?;
            if let Some(fid) = primary_fid {
                conn.execute(
                    "UPDATE file SET path = ?1, last_seen = ?2 WHERE id = ?3",
                    params![src_path, &now, fid],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            }

            if let Some(dfid) = displaced_file_id {
                conn.execute(
                    "UPDATE file SET path = ?1, last_seen = ?2 WHERE id = ?3",
                    params![dst_path, &now, dfid],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            }

            conn.execute(
                "UPDATE organize_op
                 SET status = 'reverted',
                     reason = 'rolled_back',
                     error = NULL,
                     displaced_file_id = NULL,
                     displaced_keep_path = NULL,
                     staging_tmp_path = NULL,
                     staging_tmp_dev = NULL,
                     staging_tmp_ino = NULL
                 WHERE id = ?1",
                params![op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;

            FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
            Ok(())
        })
    }

    pub fn mark_op_planned(&self, op_id: i64) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op
                 SET status = 'planned',
                     error = NULL,
                     staging_tmp_path = NULL,
                     staging_tmp_dev = NULL,
                     staging_tmp_ino = NULL
                 WHERE id = ?1",
                params![op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn mark_op_skipped(&self, op_id: i64, reason: &str) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op SET status = 'skipped', reason = ?1 WHERE id = ?2",
                params![reason, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    pub fn mark_op_failed(&self, op_id: i64, error_code: &str) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op
                 SET status = 'failed',
                     error = ?1,
                     displaced_file_id = NULL,
                     displaced_keep_path = NULL
                 WHERE id = ?2",
                params![error_code, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    /// Like `mark_op_failed` but keeps `displaced_file_id`/`displaced_keep_path`, so a later
    /// rollback can still find the occupant moved to `.mai.keep` (used by crash reconciliation).
    pub fn mark_op_failed_keep_links(&self, op_id: i64, error_code: &str) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op SET status = 'failed', error = ?1 WHERE id = ?2",
                params![error_code, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    #[allow(clippy::type_complexity)]
    pub fn find_file_by_path(&self, path: &str) -> Result<Option<(i64, Option<i64>, Option<String>)>, PortError> {
        self.pool.read(|conn| {
            conn.query_row(
                "SELECT id, edition_id, sha256 FROM file WHERE path = ?1 LIMIT 1",
                params![path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    pub fn get_file_path_by_id(&self, file_id: i64) -> Result<Option<String>, PortError> {
        self.pool.read(|conn| {
            conn.query_row(
                "SELECT path FROM file WHERE id = ?1",
                params![file_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    /// Catalogue path and stored SHA-256 of a file (identity proof for `.mai.keep` returns).
    pub fn get_file_path_and_sha(
        &self,
        file_id: i64,
    ) -> Result<Option<(String, Option<String>)>, PortError> {
        self.pool.read(|conn| {
            conn.query_row(
                "SELECT path, sha256 FROM file WHERE id = ?1",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    pub fn touches_original(&self, src: &str, dst: &str) -> Result<bool, PortError> {
        self.pool.read(|conn| conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM file f JOIN file_origin o ON o.file_id = f.id
                WHERE f.path IN (?1, ?2) AND o.kind = 'linked')",
            params![src, dst], |r| r.get(0),
        ).map_err(|e| PortError::Storage(e.to_string())))
    }

    pub fn list_files_for_preview(
        &self,
        edition_ids: Option<&[i64]>,
    ) -> Result<Vec<PreviewFileRow>, PortError> {
        self.pool.read(|conn| {
            let mut sql = String::from(
                "SELECT f.id, f.edition_id, f.path, f.ext, f.sha256,
                        e.title, w.id, w.title, e.pub_year, e.format
                 FROM file f
                 JOIN active_edition e ON e.id = f.edition_id
                 LEFT JOIN work w ON w.id = e.work_id
                 WHERE f.edition_id IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM file_origin WHERE file_id = f.id AND kind = 'linked')",
            );
            let mut bind_ids: Vec<i64> = Vec::new();
            if let Some(ids) = edition_ids {
                if ids.is_empty() {
                    return Ok(Vec::new());
                }
                let ph = vec!["?"; ids.len()].join(", ");
                sql.push_str(&format!(" AND f.edition_id IN ({ph})"));
                bind_ids.extend_from_slice(ids);
            }
            sql.push_str(" ORDER BY f.id ASC");

            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| PortError::Storage(e.to_string()))?;

            struct RawRow {
                file_id: i64,
                edition_id: i64,
                path: String,
                ext: Option<String>,
                sha256: Option<String>,
                edition_title: Option<String>,
                work_id: Option<i64>,
                work_title: Option<String>,
                pub_year: Option<i32>,
                edition_format: Option<String>,
            }

            let raw_rows = stmt
                .query_map(params_from_iter(bind_ids.iter()), |r| {
                    Ok(RawRow {
                        file_id: r.get(0)?,
                        edition_id: r.get(1)?,
                        path: r.get(2)?,
                        ext: r.get(3)?,
                        sha256: r.get(4)?,
                        edition_title: r.get(5)?,
                        work_id: r.get(6)?,
                        work_title: r.get(7)?,
                        pub_year: r.get(8)?,
                        edition_format: r.get(9)?,
                    })
                })
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;

            if raw_rows.is_empty() {
                return Ok(Vec::new());
            }

            let eids: Vec<i64> = raw_rows.iter().map(|r| r.edition_id).collect();
            let wids: Vec<i64> = raw_rows.iter().filter_map(|r| r.work_id).collect();

            let mut authors_by_work: HashMap<i64, Vec<String>> = HashMap::new();
            if !wids.is_empty() {
                let ph = vec!["?"; wids.len()].join(", ");
                let asql = format!(
                    "SELECT wa.work_id, a.name FROM work_author wa JOIN author a ON a.id = wa.author_id
                     WHERE wa.work_id IN ({ph}) ORDER BY a.id ASC"
                );
                let mut astmt = conn.prepare(&asql).map_err(|e| PortError::Storage(e.to_string()))?;
                let arows = astmt
                    .query_map(params_from_iter(wids.iter()), |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                for item in arows {
                    let (wid, name) = item.map_err(|e| PortError::Storage(e.to_string()))?;
                    authors_by_work.entry(wid).or_default().push(name);
                }
            }

            let mut idents_by_edition: HashMap<i64, Vec<(String, String)>> = HashMap::new();
            {
                let ph = vec!["?"; eids.len()].join(", ");
                let isql = format!(
                    "SELECT edition_id, scheme, value FROM identifier WHERE edition_id IN ({ph}) ORDER BY id ASC"
                );
                let mut istmt = conn.prepare(&isql).map_err(|e| PortError::Storage(e.to_string()))?;
                let irows = istmt
                    .query_map(params_from_iter(eids.iter()), |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                    })
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                for item in irows {
                    let (eid, s, v) = item.map_err(|e| PortError::Storage(e.to_string()))?;
                    idents_by_edition.entry(eid).or_default().push((s, v));
                }
            }

            Ok(raw_rows
                .into_iter()
                .map(|r| PreviewFileRow {
                    file_id: r.file_id,
                    edition_id: r.edition_id,
                    path: r.path,
                    ext: r.ext,
                    sha256: r.sha256,
                    edition_title: r.edition_title,
                    work_title: r.work_title,
                    pub_year: r.pub_year,
                    edition_format: r.edition_format,
                    authors: r
                        .work_id
                        .and_then(|wid| authors_by_work.get(&wid).cloned())
                        .unwrap_or_default(),
                    identifiers: idents_by_edition
                        .remove(&r.edition_id)
                        .unwrap_or_default(),
                })
                .collect())
        })
    }
}

fn find_edition_file_id(
    conn: &rusqlite::Connection,
    edition_id: i64,
    preferred_path: &str,
) -> Result<Option<i64>, PortError> {
    let exact: Option<i64> = conn
        .query_row(
            "SELECT id FROM file WHERE path = ?1 LIMIT 1",
            params![preferred_path],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;
    if exact.is_some() {
        return Ok(exact);
    }
    conn.query_row(
        "SELECT id FROM file WHERE edition_id = ?1
         AND NOT EXISTS (SELECT 1 FROM file_origin WHERE file_id = file.id AND kind = 'linked') ORDER BY id ASC LIMIT 1",
        params![edition_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| PortError::Storage(e.to_string()))
}

fn map_manifest_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OrganizeManifestRecord> {
    Ok(OrganizeManifestRecord {
        id: r.get(0)?,
        created_at: normalize_timestamp_opt(r.get(1)?),
        template: r.get(2)?,
        root: r.get(3)?,
        status: r.get(4)?,
        watcher_state: r.get(5)?,
        notes: r.get(6)?,
    })
}

fn read_manifest_conn(
    conn: &rusqlite::Connection,
    id: i64,
) -> Result<Option<(OrganizeManifestRecord, Vec<OrganizeOpRecord>)>, PortError> {
    let manifest = conn
        .query_row(
            "SELECT id, created_at, template, root, status, watcher_state, notes
             FROM organize_manifest WHERE id = ?1",
            params![id],
            map_manifest_row,
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let Some(manifest) = manifest else {
        return Ok(None);
    };

    let mut stmt = conn
        .prepare(
            "SELECT id, manifest_id, edition_id, src_path, dst_path, reason, status,
                    error, src_sha256, dst_sha256, displaced_file_id, displaced_keep_path,
                    staging_tmp_path, staging_tmp_dev, staging_tmp_ino
             FROM organize_op WHERE manifest_id = ?1 ORDER BY id ASC",
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let ops = stmt
        .query_map(params![id], |r| {
            Ok(OrganizeOpRecord {
                id: r.get(0)?,
                manifest_id: r.get(1)?,
                edition_id: r.get(2)?,
                src_path: r.get(3)?,
                dst_path: r.get(4)?,
                reason: r.get(5)?,
                status: r.get(6)?,
                error: r.get(7)?,
                src_sha256: r.get(8)?,
                dst_sha256: r.get(9)?,
                displaced_file_id: r.get(10)?,
                displaced_keep_path: r.get(11)?,
                staging_tmp_path: r.get(12)?,
                staging_tmp_dev: r.get(13)?,
                staging_tmp_ino: r.get(14)?,
            })
        })
        .map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    Ok(Some((manifest, ops)))
}

impl OrganizeStore for SqliteOrganizeStore<'_> {
    fn create_manifest(
        &self,
        template: &str,
        root: &str,
        watcher_state: Option<&str>,
    ) -> Result<OrganizeManifestRecord, PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            conn.execute(
                "INSERT INTO organize_manifest(created_at, template, root, status, watcher_state)
                 VALUES (?1, ?2, ?3, 'preview', ?4)",
                params![&now, template, root, watcher_state],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            let id = conn.last_insert_rowid();
            conn.query_row(
                "SELECT id, created_at, template, root, status, watcher_state, notes
                 FROM organize_manifest WHERE id = ?1",
                params![id],
                map_manifest_row,
            )
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    fn get_manifest(
        &self,
        id: i64,
    ) -> Result<Option<(OrganizeManifestRecord, Vec<OrganizeOpRecord>)>, PortError> {
        self.pool.read(|conn| read_manifest_conn(conn, id))
    }

    fn update_op_status(
        &self,
        op_id: i64,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE organize_op SET status = ?1, error = ?2 WHERE id = ?3",
                params![status, error, op_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }
}
