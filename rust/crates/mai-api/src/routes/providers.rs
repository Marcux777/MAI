use std::collections::BTreeMap;

use axum::extract::State;
use axum::Json;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use mai_core::domain::{Candidate, LocalMetadata};
use mai_core::matching::{reconcile, score_candidate};
use mai_core::ports::{BookRepository, MetadataProvider, PortError};
use mai_db::SqliteBookRepository;
use mai_runtime::lookup::takes_full_metadata;

use crate::middleware::RequireAdminAuth;
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ProviderFetchRequest {
    pub edition_id: i64,
    pub providers: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub auto_apply: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize)]
pub struct CandidateInfoOut {
    pub stage: String,
    pub provider: String,
    pub score: f64,
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub ids: BTreeMap<String, String>,
    pub publisher: Option<String>,
    pub year: Option<i32>,
    pub pages: Option<i32>,
    pub language: Option<String>,
    pub cover_url: Option<String>,
    pub categories: Vec<String>,
    pub series: Option<String>,
    pub series_position: Option<f64>,
}

#[derive(Serialize)]
pub struct ProviderFetchResponse {
    pub edition_id: i64,
    pub auto_applied: bool,
    pub top_score: f64,
    pub candidates: Vec<CandidateInfoOut>,
}

pub async fn fetch(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    Json(body): Json<ProviderFetchRequest>,
) -> Result<Json<ProviderFetchResponse>, ApiError> {
    if body.edition_id <= 0 {
        return Err(ApiError::unprocessable("edition_id inválido"));
    }

    // Esta rota manda a ficha inteira: plugins ficam de fora e só entram pela busca da interface
    // (`search_catalogs`, PLG-4 e PLG-8).
    let full = state.providers.iter().filter(|p| takes_full_metadata(p.as_ref()));
    let selected: Vec<std::sync::Arc<dyn MetadataProvider>> = match body.providers {
        Some(ref allow) => {
            let allow_lower: Vec<String> = allow.iter().map(|s| s.to_ascii_lowercase()).collect();
            full.filter(|p| allow_lower.contains(&p.name().to_ascii_lowercase())).cloned().collect()
        }
        None => full.cloned().collect(),
    };

    if selected.is_empty() {
        return Err(ApiError::bad_request("Nenhum provedor selecionado"));
    }

    let pool = state.pool.clone();
    let edition_id = body.edition_id;
    let auto_apply = body.auto_apply;

    let resp = tokio::task::spawn_blocking(move || -> Result<ProviderFetchResponse, ApiError> {
        let detail = SqliteBookRepository::new(&pool)
            .get_detail(edition_id)
            .map_err(ApiError::from)?
            .ok_or_else(|| ApiError::not_found("Edição não encontrada"))?;

        let local = LocalMetadata {
            title: Some(detail.title.clone()),
            authors: detail.authors.clone(),
            identifiers: detail.identifiers.iter().map(|i| i.value.clone()).collect(),
            language: detail.language.clone(),
            year: detail.year,
            pages: detail.pages,
        };

        let mut scored = Vec::new();
        for p in &selected {
            if let Ok(cands) = p.search(&local) {
                for cand in cands {
                    let (score, title_sim, author_sim) = score_candidate(&local, &cand);
                    scored.push(mai_core::domain::ScoredCandidate {
                        stage: "search".into(),
                        candidate: cand,
                        score,
                        title_sim,
                        author_sim,
                    });
                }
            }
        }

        let outcome = reconcile(scored);
        let auto_applied = auto_apply && outcome.chosen.is_some();

        if auto_applied {
            if let Some(ref chosen) = outcome.chosen {
                apply_candidate_to_db(&pool, edition_id, chosen, outcome.top_score)?;
            }
        }

        record_identify_and_events(
            &pool,
            edition_id,
            &outcome.ranked,
            if auto_applied {
                outcome.chosen.as_ref()
            } else {
                None
            },
            outcome.top_score,
        )?;

        let candidates = outcome
            .ranked
            .into_iter()
            .map(|sc| CandidateInfoOut {
                stage: sc.stage,
                provider: sc.candidate.source,
                score: sc.score,
                title: sc.candidate.title,
                authors: sc.candidate.authors,
                ids: sc.candidate.ids,
                publisher: sc.candidate.publisher,
                year: sc.candidate.year,
                pages: sc.candidate.pages,
                language: sc.candidate.language,
                cover_url: sc.candidate.cover_url,
                categories: sc.candidate.categories,
                series: sc.candidate.series,
                series_position: sc.candidate.series_position,
            })
            .collect();

        Ok(ProviderFetchResponse {
            edition_id,
            auto_applied,
            top_score: outcome.top_score,
            candidates,
        })
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok(Json(resp))
}

pub fn apply_candidate_to_db(
    pool: &mai_db::DbPool,
    edition_id: i64,
    cand: &Candidate,
    score: f64,
) -> Result<(), ApiError> {
    pool.write_immediate(|conn| mai_db::books::apply_candidate_tx(conn, edition_id, cand, score))
        .map_err(ApiError::from)
}

fn record_identify_and_events(
    pool: &mai_db::DbPool,
    edition_id: i64,
    ranked: &[mai_core::domain::ScoredCandidate],
    chosen: Option<&Candidate>,
    top_score: f64,
) -> Result<(), ApiError> {
    let candidates_json = mai_core::domain::candidates_to_json(ranked);
    let chosen_provider = chosen.map(|c| c.source.clone());
    let auto_accepted = chosen.is_some();

    pool.write_immediate(|conn| {
        conn.execute(
            "INSERT INTO identify_result(edition_id, auto_accepted, chosen_provider, top_score, candidates_json) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(edition_id) DO UPDATE SET \
               auto_accepted = excluded.auto_accepted, \
               chosen_provider = excluded.chosen_provider, \
               top_score = excluded.top_score, \
               candidates_json = excluded.candidates_json",
            params![
                edition_id,
                if auto_accepted { 1 } else { 0 },
                chosen_provider,
                top_score,
                candidates_json
            ],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

        for (rank, sc) in ranked.iter().enumerate() {
            let is_chosen = chosen
                .map(|c| c.source == sc.candidate.source && c.title == sc.candidate.title)
                .unwrap_or(false);
            conn.execute(
                "INSERT INTO match_event(edition_id, stage, provider, candidate_rank, score, accepted) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![edition_id, &sc.stage, &sc.candidate.source, rank as i64, sc.score, if is_chosen { 1 } else { 0 }],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        }
        Ok(())
    })
    .map_err(ApiError::from)
}
