use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use mai_core::ports::BookRepository;
use mai_core::social::{parse_goodreads_csv, GoodreadsSyncOptions, GoodreadsSyncResult};
use mai_db::SqliteBookRepository;

use crate::middleware::RequireAdminAuth;
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct GoodreadsQuery {
    #[serde(default = "default_true")]
    pub create_missing: bool,
    #[serde(default = "default_true")]
    pub apply_read_status: bool,
    #[serde(default)]
    pub force_read_status: bool,
    #[serde(default = "default_true")]
    pub apply_rating: bool,
    #[serde(default)]
    pub overwrite_rating: bool,
    #[serde(default = "default_true")]
    pub apply_tags: bool,
    #[serde(default)]
    pub include_bookshelves: bool,
    pub tag_prefix: Option<String>,
    #[serde(default = "default_true")]
    pub apply_identifiers: bool,
    #[serde(default)]
    pub dry_run: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize)]
pub struct GoodreadsImportResponse {
    pub status: &'static str,
    pub summary: GoodreadsSyncResult,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

pub async fn import_goodreads(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    Query(q): Query<GoodreadsQuery>,
    crate::routes::imports::CappedMultipart(mut multipart, cap): crate::routes::imports::CappedMultipart,
) -> Result<Json<GoodreadsImportResponse>, ApiError> {
    let permit = state
        .upload_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ApiError::internal("Upload indisponível"))?;
    let max_csv = state.cfg.max_csv_bytes;
    let mut csv_bytes: Option<Vec<u8>> = None;

    let mut part_index = 0usize;
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|_| cap.reject(ApiError::bad_request("Multipart inválido")))?
    {
        part_index += 1;
        crate::routes::imports::check_part_limits(part_index, &field)?;
        if field.name() != Some("file") {
            continue;
        }
        // S-G: one file per envelope; the limits keep applying to every later part.
        if csv_bytes.is_some() {
            return Err(ApiError::payload_too_large("Apenas um arquivo por envio"));
        }
        let mut buf = Vec::new();
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|_| cap.reject(ApiError::bad_request("Falha ao ler CSV")))?
        {
            if buf.len().saturating_add(chunk.len()) > max_csv {
                return Err(ApiError::payload_too_large("CSV excede limite máximo"));
            }
            buf.extend_from_slice(&chunk);
        }
        csv_bytes = Some(buf);
    }

    let Some(bytes) = csv_bytes else {
        return Err(ApiError::unprocessable("Campo 'file' obrigatório"));
    };

    let options = GoodreadsSyncOptions {
        create_missing: q.create_missing,
        apply_read_status: q.apply_read_status,
        force_read_status: q.force_read_status,
        apply_rating: q.apply_rating,
        overwrite_rating: q.overwrite_rating,
        apply_tags: q.apply_tags,
        include_bookshelves: q.include_bookshelves,
        tag_prefix: q.tag_prefix,
        apply_identifiers: q.apply_identifiers,
        dry_run: q.dry_run,
    };

    let pool = state.pool.clone();
    // The slot moves into the blocking job: cancelling the HTTP future cannot free it early (S-G).
    let result = tokio::task::spawn_blocking(move || -> Result<GoodreadsSyncResult, ApiError> {
        let _permit = permit;
        let rows = parse_goodreads_csv(&bytes).map_err(|e| ApiError::bad_request(e.to_string()))?;
        SqliteBookRepository::new(&pool)
            .sync_goodreads(&rows, &options)
            .map_err(ApiError::from)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    Ok(Json(GoodreadsImportResponse {
        status: if q.dry_run { "dry-run" } else { "imported" },
        summary: result,
        warnings: Vec::new(),
        errors: Vec::new(),
    }))
}
