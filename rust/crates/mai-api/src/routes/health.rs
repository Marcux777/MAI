use axum::extract::State;
use axum::Json;
use serde::Serialize;

use crate::state::AppState;

#[derive(Serialize)]
pub struct HealthStatus {
    pub status: &'static str,
    pub db: &'static str,
}

pub async fn health_check(State(state): State<AppState>) -> Json<HealthStatus> {
    let pool = state.pool.clone();
    let db_ok = tokio::task::spawn_blocking(move || {
        pool.read(|conn| {
            let one: i64 = conn
                .query_row("SELECT 1", [], |r| r.get(0))
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))?;
            Ok(one == 1)
        })
        .unwrap_or(false)
    })
    .await
    .unwrap_or(false);

    if db_ok {
        Json(HealthStatus {
            status: "ok",
            db: "ok",
        })
    } else {
        Json(HealthStatus {
            status: "degraded",
            db: "error",
        })
    }
}
