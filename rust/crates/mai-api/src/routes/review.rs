use std::collections::BTreeMap;

use axum::extract::{Query, State};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use mai_core::domain::Candidate;
use mai_core::ports::PortError;
use mai_db::SqliteBookRepository;

use crate::middleware::{Redactor, RequireAdminAuth};
use crate::routes::providers::apply_candidate_to_db;
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ReviewPendingQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_min_score")]
    pub min_score: f64,
    /// Absent: `top_score < 0.85`. Explicit: `top_score <= max_score` (spec REQ2).
    #[serde(default)]
    pub max_score: Option<f64>,
}

fn default_limit() -> usize {
    50
}
fn default_min_score() -> f64 {
    0.65
}
const DEFAULT_MAX_SCORE: f64 = 0.85;

#[derive(Serialize)]
pub struct ReviewQueueItemOut {
    pub edition_id: i64,
    pub work_title: String,
    pub edition_title: Option<String>,
    pub top_score: f64,
    pub file_path: Option<String>,
    pub auto_accepted: bool,
    pub candidates: Vec<serde_json::Value>,
}

#[derive(Serialize)]
pub struct ReviewQueueOut {
    pub total: i64,
    pub items: Vec<ReviewQueueItemOut>,
}

pub async fn review_pending(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Query(q): Query<ReviewPendingQuery>,
) -> Result<Json<ReviewQueueOut>, ApiError> {
    if q.limit < 1 || q.limit > 200 {
        return Err(ApiError::unprocessable("limit deve estar entre 1 e 200"));
    }
    let pool = state.pool.clone();
    let (total, rows) = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).list_pending_reviews(
            q.min_score,
            q.max_score.unwrap_or(DEFAULT_MAX_SCORE),
            q.max_score.is_some(),
            q.limit,
            q.offset,
        )
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    let items = rows
        .into_iter()
        .map(|item| {
            let candidates: Vec<serde_json::Value> =
                serde_json::from_str::<Vec<serde_json::Value>>(&item.candidates_json)
                    .unwrap_or_default()
                    .iter()
                    .map(mai_core::domain::normalize_candidate_entry)
                    .collect();
            ReviewQueueItemOut {
                edition_id: item.edition_id,
                work_title: item.work_title,
                edition_title: item.edition_title,
                top_score: (item.top_score_thousandths as f64) / 1000.0,
                file_path: item.file_path.map(|p| redactor.path_str(&p)),
                auto_accepted: item.auto_accepted,
                candidates,
            }
        })
        .collect();

    Ok(Json(ReviewQueueOut { total, items }))
}

#[derive(Deserialize)]
pub struct ReviewResolveRequest {
    pub edition_id: i64,
    pub candidate_index: Option<usize>,
    #[serde(default)]
    pub reject: bool,
}

#[derive(Serialize)]
pub struct ReviewResolveResponse {
    pub edition_id: i64,
    pub status: String,
    pub provider: Option<String>,
}

pub async fn review_resolve(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    Json(body): Json<ReviewResolveRequest>,
) -> Result<Json<ReviewResolveResponse>, ApiError> {
    if body.edition_id <= 0 {
        return Err(ApiError::unprocessable("edition_id inválido"));
    }
    if !body.reject && body.candidate_index.is_none() {
        return Err(ApiError::unprocessable(
            "candidate_index é obrigatório quando reject=False",
        ));
    }

    let pool = state.pool.clone();
    let edition_id = body.edition_id;

    let resp = tokio::task::spawn_blocking(move || -> Result<ReviewResolveResponse, ApiError> {
        let candidates_json: Option<String> = pool
            .read(|conn| {
                conn.query_row(
                    "SELECT candidates_json FROM identify_result WHERE edition_id = ?1",
                    params![edition_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| PortError::Storage(e.to_string()))
            })
            .map_err(ApiError::from)?;

        let Some(raw_json) = candidates_json else {
            return Err(ApiError::not_found("Revisão não encontrada para esta edição"));
        };

        if body.reject {
            pool.write_immediate(|conn| {
                conn.execute(
                    "UPDATE identify_result SET auto_accepted = 1, chosen_provider = 'rejected' WHERE edition_id = ?1",
                    params![edition_id],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
                Ok(())
            })
            .map_err(ApiError::from)?;
            return Ok(ReviewResolveResponse {
                edition_id,
                status: "rejected".to_string(),
                provider: None,
            });
        }

        let cands: Vec<serde_json::Value> = serde_json::from_str(&raw_json)
            .map_err(|_| ApiError::bad_request("candidates_json inválido"))?;
        let idx = body.candidate_index.unwrap_or(0);
        let Some(chosen_raw) = cands.get(idx) else {
            return Err(ApiError::bad_request("candidate_index fora do intervalo"));
        };
        let chosen_norm = mai_core::domain::normalize_candidate_entry(chosen_raw);
        let chosen_val = &chosen_norm;

        let provider = chosen_val
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let score = chosen_val
            .get("score")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0);
        let ids: BTreeMap<String, String> = chosen_val
            .get("ids")
            .and_then(|v| v.as_object())
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let authors: Vec<String> = chosen_val
            .get("authors")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let categories: Vec<String> = chosen_val
            .get("categories")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        let cand = Candidate {
            source: provider.clone(),
            title: chosen_val.get("title").and_then(|v| v.as_str()).map(String::from),
            authors,
            year: chosen_val.get("year").and_then(|v| v.as_i64()).map(|n| n as i32),
            publisher: chosen_val.get("publisher").and_then(|v| v.as_str()).map(String::from),
            language: chosen_val.get("language").and_then(|v| v.as_str()).map(String::from),
            ids,
            cover_url: chosen_val.get("cover_url").and_then(|v| v.as_str()).map(String::from),
            pages: chosen_val.get("pages").and_then(|v| v.as_i64()).map(|n| n as i32),
            author_ids: BTreeMap::new(),
            categories,
            series: chosen_val.get("series").and_then(|v| v.as_str()).map(String::from),
            series_position: chosen_val.get("series_position").and_then(|v| v.as_f64()),
            payload_json: chosen_val.get("payload").map(|v| v.to_string()),
        };

        apply_candidate_to_db(&pool, edition_id, &cand, score)?;

        pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE identify_result SET auto_accepted = 1, chosen_provider = ?1 WHERE edition_id = ?2",
                params![&provider, edition_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })
        .map_err(ApiError::from)?;

        Ok(ReviewResolveResponse {
            edition_id,
            status: "accepted".to_string(),
            provider: Some(provider),
        })
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok(Json(resp))
}
