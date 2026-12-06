use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use mai_db::books::{resolve_review_tx, ReviewChoice};
use mai_db::SqliteBookRepository;

use crate::middleware::{Redactor, RequireAdminAuth};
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
        let choice = if body.reject {
            ReviewChoice::Reject
        } else {
            ReviewChoice::Candidate(body.candidate_index.unwrap_or(0))
        };
        let resolved = pool
            .write_immediate(|conn| resolve_review_tx(conn, edition_id, choice))
            .map_err(ApiError::from)?;
        Ok(ReviewResolveResponse {
            edition_id,
            status: resolved.status.to_string(),
            provider: resolved.provider,
        })
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok(Json(resp))
}
