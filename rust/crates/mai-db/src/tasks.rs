use mai_core::domain::TaskRecord;
use mai_core::ports::{PortError, TaskStore};
use rusqlite::{params, OptionalExtension};

use crate::pool::DbPool;
use crate::time::{normalize_timestamp_opt, now_utc_sqlite};

pub struct SqliteTaskStore<'a> {
    pool: &'a DbPool,
}

impl<'a> SqliteTaskStore<'a> {
    pub fn new(pool: &'a DbPool) -> Self {
        Self { pool }
    }

    pub fn counts(&self) -> Result<(i64, i64), PortError> {
        self.pool.read(|conn| {
            let pending: i64 = conn
                .query_row("SELECT COUNT(*) FROM task WHERE status = 'pending'", [], |r| r.get(0))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let running: i64 = conn
                .query_row("SELECT COUNT(*) FROM task WHERE status = 'running'", [], |r| r.get(0))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok((pending, running))
        })
    }

    pub fn update_result_json(&self, id: i64, result_json: &str) -> Result<(), PortError> {
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE task SET result_json = ?1 WHERE id = ?2",
                params![result_json, id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }
}

fn map_task_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRecord> {
    Ok(TaskRecord {
        id: r.get(0)?,
        kind: r.get(1)?,
        payload_json: r.get(2)?,
        status: r.get(3)?,
        result_json: r.get(4)?,
        attempts: r.get(5)?,
        created_at: normalize_timestamp_opt(r.get(6)?),
        started_at: normalize_timestamp_opt(r.get(7)?),
        finished_at: normalize_timestamp_opt(r.get(8)?),
    })
}

impl TaskStore for SqliteTaskStore<'_> {
    fn enqueue(&self, kind: &str, payload_json: Option<&str>) -> Result<TaskRecord, PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            conn.execute(
                "INSERT INTO task(kind, payload_json, status, attempts, created_at)
                 VALUES (?1, ?2, 'pending', 0, ?3)",
                params![kind, payload_json, &now],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            let id = conn.last_insert_rowid();
            conn.query_row(
                "SELECT id, kind, payload_json, status, result_json, attempts, created_at, started_at, finished_at
                 FROM task WHERE id = ?1",
                params![id],
                map_task_row,
            )
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    fn get_task(&self, id: i64) -> Result<Option<TaskRecord>, PortError> {
        self.pool.read(|conn| {
            conn.query_row(
                "SELECT id, kind, payload_json, status, result_json, attempts, created_at, started_at, finished_at
                 FROM task WHERE id = ?1",
                params![id],
                map_task_row,
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    fn list_tasks(&self, limit: usize) -> Result<Vec<TaskRecord>, PortError> {
        self.pool.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, kind, payload_json, status, result_json, attempts, created_at, started_at, finished_at
                     FROM task ORDER BY id DESC LIMIT ?1",
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params![limit as i64], map_task_row)
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(rows)
        })
    }

    fn claim_next(&self) -> Result<Option<TaskRecord>, PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            let next_id: Option<i64> = conn
                .query_row(
                    "SELECT id FROM task WHERE status = 'pending' ORDER BY id ASC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| PortError::Storage(e.to_string()))?;

            let Some(id) = next_id else {
                return Ok(None);
            };

            conn.query_row(
                "UPDATE task SET status = 'running', started_at = ?1
                 WHERE id = ?2 AND status = 'pending'
                 RETURNING id, kind, payload_json, status, result_json, attempts, created_at, started_at, finished_at",
                params![&now, id],
                map_task_row,
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))
        })
    }

    fn complete(&self, id: i64, status: &str, result_json: Option<&str>) -> Result<(), PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE task SET status = ?1, result_json = ?2, finished_at = ?3
                 WHERE id = ?4 AND status = 'running'",
                params![status, result_json, &now, id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
    }

    fn boot_recover(&self, max_attempts: i32) -> Result<usize, PortError> {
        let now = now_utc_sqlite();
        self.pool.write_immediate(|conn| {
            let requeued = conn
                .execute(
                    "UPDATE task
                     SET status = 'pending',
                         attempts = attempts + 1,
                         started_at = NULL,
                         finished_at = NULL,
                         result_json = NULL
                     WHERE status = 'running' AND attempts < ?1",
                    params![max_attempts],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;

            let failed = conn
                .execute(
                    "UPDATE task
                     SET status = 'failed',
                         finished_at = ?1,
                         result_json = '{\"error\":\"max_attempts_exceeded\"}'
                     WHERE status = 'running' AND attempts >= ?2",
                    params![&now, max_attempts],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;

            Ok(requeued + failed)
        })
    }
}
