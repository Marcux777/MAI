pub mod auth;
pub mod config;
pub mod middleware;
pub mod routes;
pub mod security;
pub mod state;

use axum::{
    extract::DefaultBodyLimit,
    middleware::from_fn_with_state,
    routing::{get, patch, post},
    Router,
};
use state::AppState;

pub fn router(state: AppState) -> Router {
    use routes::*;
    let static_dir = state
        .cfg
        .static_dir
        .clone()
        .unwrap_or_else(|| "src/mai/static".into());
    let app_dir = state
        .cfg
        .ui_dist_dir
        .clone()
        .unwrap_or_else(|| "ui/dist".into());
    Router::new()
        .nest_service("/static", tower_http::services::ServeDir::new(static_dir))
        .nest_service("/app", tower_http::services::ServeDir::new(app_dir))
        .route("/health", get(health::health_check))
        .route("/auth/login", post(auth::login))
        .route("/books", get(books::list_books))
        .route("/books/bulk/delete", post(books::bulk_delete_books))
        .route("/books/bulk", patch(books::bulk_update_books))
        .route(
            "/books/{edition_id}",
            get(books::get_book_detail)
                .patch(books::update_book)
                .delete(books::delete_book),
        )
        .route("/stats", get(books::get_stats))
        .route(
            "/collections",
            get(books::list_collections).post(books::create_collection),
        )
        .route(
            "/collections/{id}",
            patch(books::rename_collection).delete(books::delete_collection),
        )
        .route(
            "/collections/{id}/items",
            post(books::add_collection_items).delete(books::remove_collection_items),
        )
        .route("/system/config", get(system::get_system_config))
        .route("/import/scan", post(imports::scan))
        .route(
            "/import/watch",
            post(imports::start_watch).delete(imports::stop_watch),
        )
        .route(
            "/import/upload",
            post(imports::upload)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::disable())
                .layer::<_, std::convert::Infallible>(
                    tower_http::limit::RequestBodyLimitLayer::new(
                        state.cfg.max_upload_bytes.saturating_add(65536),
                    ),
                )
                .layer::<_, std::convert::Infallible>(
                    tower_http::timeout::TimeoutLayer::with_status_code(
                        axum::http::StatusCode::REQUEST_TIMEOUT,
                        upload_request_timeout(),
                    ),
                ),
        )
        .route("/organize/preview", post(organize::preview))
        .route("/organize/apply/{manifest_id}", post(organize::apply))
        .route("/organize/rollback/{manifest_id}", post(organize::rollback))
        .route("/organize/{manifest_id}", get(organize::detail))
        .route("/providers/fetch", post(providers::fetch))
        .route("/files/attach", post(files::attach_file))
        .route(
            "/files/{file_id}",
            axum::routing::delete(files::delete_file),
        )
        .route("/review-pending", get(review::review_pending))
        .route("/review/resolve", post(review::review_resolve))
        .route(
            "/social/goodreads/import",
            post(social::import_goodreads)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::disable())
                .layer::<_, std::convert::Infallible>(
                    tower_http::limit::RequestBodyLimitLayer::new(
                        state.cfg.max_csv_bytes.saturating_add(65536),
                    ),
                )
                .layer::<_, std::convert::Infallible>(
                    tower_http::timeout::TimeoutLayer::with_status_code(
                        axum::http::StatusCode::REQUEST_TIMEOUT,
                        upload_request_timeout(),
                    ),
                ),
        )
        .route("/tasks", get(tasks::list_tasks))
        .route("/tasks/{task_id}", get(tasks::get_task))
        .route("/ws/status", get(events::ws_status))
        .route("/opds/catalog", get(opds::opds_catalog))
        .route("/opds/file/{file_id}", get(opds::opds_file))
        .route("/dashboard/organize", get(system::organize_dashboard))
        .layer(DefaultBodyLimit::max(state.cfg.max_json_bytes))
        .layer(from_fn_with_state(
            state.clone(),
            middleware::browser_boundary_middleware,
        ))
        .with_state(state)
}

/// Request deadline of the upload/CSV routes (120 s). Only a `test-failpoints` build honours
/// `MAI_TEST_UPLOAD_TIMEOUT_MS`, so tests can cancel a request inside its first blocking job.
fn upload_request_timeout() -> std::time::Duration {
    #[cfg(feature = "test-failpoints")]
    if let Some(ms) = std::env::var("MAI_TEST_UPLOAD_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return std::time::Duration::from_millis(ms);
    }
    std::time::Duration::from_secs(120)
}
