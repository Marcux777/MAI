use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct LoginResponse {
    pub token: String,
    pub user: serde_json::Value,
}

pub async fn login(
    State(state): State<AppState>,
    _headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let rate_key = "login";
    if state.auth.rate_limited(rate_key) {
        let mut err = ApiError::unauthorized();
        err.no_store = true;
        return Err(err);
    }

    if !state.auth.verify_login(&body.username, &body.password) {
        state.auth.record_failure(rate_key);
        let mut err = ApiError::unauthorized();
        err.no_store = true;
        return Err(err);
    }

    state.auth.clear_failures(rate_key);

    let mut resp = (
        StatusCode::OK,
        Json(LoginResponse {
            token: state.auth.api_token.clone(),
            user: json!({ "name": state.auth.admin_username }),
        }),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}
