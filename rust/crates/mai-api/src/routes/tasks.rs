use axum::extract::{Path as AxumPath, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use mai_core::domain::TaskRecord;
use mai_core::ports::TaskStore;
use mai_db::tasks::SqliteTaskStore;
use mai_db::time::normalize_timestamp_opt;

use crate::middleware::{Redactor, RequireAdminAuth};
use crate::security::{ApiError, PathRedactor};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ListTasksQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
    pub status: Option<String>,
    pub kind: Option<String>,
}

fn default_limit() -> usize {
    50
}

#[derive(Serialize)]
pub struct TaskItemOut {
    pub id: i64,
    pub kind: String,
    pub label: String,
    pub status: String,
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub payload: Option<serde_json::Value>,
    pub result: Option<serde_json::Value>,
}

#[derive(Serialize)]
pub struct TaskQueueResponse {
    pub total: usize,
    pub pending: i64,
    pub running: i64,
    pub items: Vec<TaskItemOut>,
}

fn task_label(kind: &str) -> String {
    match kind {
        "import_scan" => "Importação de biblioteca".to_string(),
        "organize_apply" => "Organização de arquivos".to_string(),
        "organize_rollback" => "Rollback de organização".to_string(),
        other => other.to_string(),
    }
}

/// S-D: the only keys a task summary may carry (Rust and legacy Python producers). Legacy maps can
/// have arbitrary keys (e.g. a path used as a key): anything else is dropped, and only flat
/// numeric values are kept.
const SUMMARY_KEYS: &[&str] = &[
    "total", "ok", "failed", "skipped", "done", "reverted", "planned",
];

fn summary_projection(v: &serde_json::Value) -> Option<serde_json::Value> {
    let m = v.as_object()?;
    Some(serde_json::Value::Object(
        SUMMARY_KEYS
            .iter()
            .filter_map(|k| {
                m.get(*k)
                    .filter(|v| v.is_number())
                    .map(|v| ((*k).to_string(), v.clone()))
            })
            .collect(),
    ))
}

/// S-D: in a REDACTED response the legacy `code` becomes a controlled value: a sanitized error
/// code (`E_` + uppercase/underscore/digits) or `E_UNKNOWN`.
fn controlled_code(s: &str) -> String {
    let ok = s.len() <= 64
        && s.starts_with("E_")
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        s.to_string()
    } else {
        "E_UNKNOWN".to_string()
    }
}

/// S-D: in a REDACTED response the legacy `error` becomes a controlled value: the sanitized
/// marker the runtime writes, or a generic message. Free text is never echoed.
fn controlled_error(s: &str) -> String {
    if s == "task_execution_failed" {
        s.to_string()
    } else {
        "task_failed".to_string()
    }
}

/// S-D: `payload`/`result` are PROJECTED per task kind (allowlist), never passed through; every
/// remaining string goes through the path redaction policy, including legacy error messages with
/// a path in the middle of the text.
fn project_payload(
    kind: &str,
    raw: Option<serde_json::Value>,
    r: &PathRedactor,
) -> Option<serde_json::Value> {
    let obj = raw?.as_object()?.clone();
    let mut out = serde_json::Map::new();
    match kind {
        "import_scan" => {
            if let Some(paths) = obj.get("paths").and_then(|p| p.as_array()) {
                let list: Vec<serde_json::Value> = paths
                    .iter()
                    .filter_map(|p| p.as_str())
                    .map(|p| serde_json::Value::String(r.path_str(p)))
                    .collect();
                out.insert("paths".into(), serde_json::Value::Array(list));
            }
        }
        "organize_apply" | "organize_rollback" => {
            // S-D: typed projection: a numeric id and a list of status words only.
            if let Some(v) = obj.get("manifest_id").filter(|v| v.is_number()) {
                out.insert("manifest_id".into(), v.clone());
            }
            if let Some(list) = obj.get("statuses").and_then(|v| v.as_array()) {
                let words: Vec<serde_json::Value> = list
                    .iter()
                    .filter_map(|s| s.as_str())
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= 32
                            && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                    })
                    .map(|s| serde_json::Value::String(s.to_string()))
                    .collect();
                out.insert("statuses".into(), serde_json::Value::Array(words));
            }
        }
        _ => {}
    }
    Some(serde_json::Value::Object(out))
}

fn project_result(
    kind: &str,
    raw: Option<serde_json::Value>,
    r: &PathRedactor,
) -> Option<serde_json::Value> {
    let obj = raw?.as_object()?.clone();
    let mut out = serde_json::Map::new();
    if let Some(s) = obj.get("error").and_then(|v| v.as_str()) {
        let v = if r.redact {
            controlled_error(s)
        } else {
            s.to_string()
        };
        out.insert("error".into(), serde_json::Value::String(v));
    }
    if let Some(s) = obj.get("code").and_then(|v| v.as_str()) {
        let v = if r.redact {
            controlled_code(s)
        } else {
            s.to_string()
        };
        out.insert("code".into(), serde_json::Value::String(v));
    }
    if matches!(kind, "import_scan" | "organize_apply" | "organize_rollback") {
        if let Some(id) = obj.get("manifest_id").and_then(|v| v.as_i64()) {
            out.insert("manifest_id".into(), id.into());
        }
        if let Some(sum) = obj.get("summary").and_then(summary_projection) {
            out.insert("summary".into(), sum);
        }
        if let Some(prog) = obj.get("progress").and_then(|v| v.as_object()) {
            let mut p = serde_json::Map::new();
            for key in ["current", "total", "percent"] {
                if let Some(n) = prog.get(key).filter(|v| v.is_number()) {
                    p.insert(key.into(), n.clone());
                }
            }
            // Free-text progress messages (legacy: "Processado <arquivo>") are dropped when the
            // response is redacted.
            if let Some(m) = prog.get("message").and_then(|v| v.as_str()) {
                if !r.redact {
                    p.insert("message".into(), serde_json::Value::String(m.to_string()));
                }
            }
            out.insert("progress".into(), serde_json::Value::Object(p));
        }
    }
    Some(serde_json::Value::Object(out))
}

fn map_task(t: TaskRecord, redactor: &PathRedactor) -> TaskItemOut {
    let payload = project_payload(
        &t.kind,
        t.payload_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .filter(|v| v.is_object()),
        redactor,
    );
    let result = project_result(
        &t.kind,
        t.result_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .filter(|v| v.is_object()),
        redactor,
    );

    TaskItemOut {
        id: t.id,
        kind: t.kind.clone(),
        label: task_label(&t.kind),
        status: t.status,
        created_at: normalize_timestamp_opt(t.created_at),
        started_at: normalize_timestamp_opt(t.started_at),
        finished_at: normalize_timestamp_opt(t.finished_at),
        payload,
        result,
    }
}

pub async fn list_tasks(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Query(q): Query<ListTasksQuery>,
) -> Result<Json<TaskQueueResponse>, ApiError> {
    if q.limit < 1 || q.limit > 200 {
        return Err(ApiError::unprocessable("limit deve estar entre 1 e 200"));
    }

    let pool = state.pool.clone();
    let (all_tasks, (pending, running)) = tokio::task::spawn_blocking(move || {
        let store = SqliteTaskStore::new(&pool);
        let list = store.list_tasks(500)?;
        let counts = store.counts()?;
        Ok::<_, mai_core::ports::PortError>((list, counts))
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    let filtered: Vec<TaskRecord> = all_tasks
        .into_iter()
        .filter(|t| q.status.as_deref().is_none_or(|s| t.status == s))
        .filter(|t| q.kind.as_deref().is_none_or(|k| t.kind == k))
        .collect();

    let total = filtered.len();
    let items = filtered
        .into_iter()
        .skip(q.offset)
        .take(q.limit)
        .map(|t| map_task(t, &redactor))
        .collect();

    Ok(Json(TaskQueueResponse {
        total,
        pending,
        running,
        items,
    }))
}

pub async fn get_task(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    AxumPath(task_id): AxumPath<i64>,
) -> Result<Json<TaskItemOut>, ApiError> {
    let pool = state.pool.clone();
    let task = tokio::task::spawn_blocking(move || SqliteTaskStore::new(&pool).get_task(task_id))
        .await
        .map_err(|_| ApiError::internal("Erro interno"))?
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::not_found("Task não encontrada"))?;

    Ok(Json(map_task(task, &redactor)))
}
