use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::Json;

use crate::config::SystemConfigDto;
use crate::middleware::{Redactor, RequireAdminAuth};
use crate::security::ApiError;
use crate::state::AppState;

pub async fn get_system_config(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
) -> Json<SystemConfigDto> {
    let cfg = &state.cfg;
    let db_raw = cfg.db_path.to_string_lossy().into_owned();
    let upload_raw = cfg.upload_dir.to_string_lossy().into_owned();

    Json(SystemConfigDto {
        db_path: redactor.dir_str(&db_raw),
        upload_dir: redactor.dir_str(&upload_raw),
        watch_paths: cfg
            .watch_paths
            .iter()
            .map(|p| redactor.dir_str(&p.to_string_lossy()))
            .collect(),
        organizer_roots: cfg
            .organizer_roots
            .iter()
            .map(|p| redactor.dir_str(&p.to_string_lossy()))
            .collect(),
        provider_timeout: cfg.provider_timeout_secs,
        google_books_configured: cfg.google_books_key.is_some(),
        pdf_ocr_enabled: cfg.pdf_ocr_enabled,
        pdf_ocr_lang: cfg.pdf_ocr_lang.clone(),
        pdf_ocr_max_pages: cfg.pdf_ocr_max_pages,
        organizer_template: cfg.organizer_template.clone(),
        qt_theme: cfg.qt_theme.clone(),
        api_host: cfg.api_host.clone(),
        api_port: cfg.api_port,
        paths_redacted: redactor.redact,
    })
}

pub async fn organize_dashboard(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
) -> Result<impl IntoResponse, ApiError> {
    let static_dir = state
        .cfg
        .static_dir
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from("src/mai/static"));
    let path = static_dir.join("organize_dashboard.html");
    let content = tokio::fs::read_to_string(&path)
        .await
        .map_err(|_| ApiError::not_found("Dashboard estático não disponível"))?;

    let mut resp = (StatusCode::OK, Html(content)).into_response();
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'; object-src 'none'; frame-ancestors 'none'"),
    );
    Ok(resp)
}
