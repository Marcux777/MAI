use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use mai_core::domain::{BookFilter, BookPatch, BulkUpdate, EditionDetail};
use mai_core::ports::{BookRepository, PortError};
use mai_db::SqliteBookRepository;

use crate::middleware::{Redactor, RequireAdminAuth};
use crate::security::{ApiError, PathRedactor};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ListBooksQuery {
    pub q: Option<String>,
    pub author: Option<String>,
    pub tag: Option<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub collection_id: Option<i64>,
    #[serde(default)]
    pub unfiled_only: bool,
    pub read_status: Option<String>,
    pub format: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

fn default_limit() -> usize {
    25
}

#[derive(Serialize)]
pub struct FileSchema {
    pub id: i64,
    pub path: String,
    pub mime: Option<String>,
}

#[derive(Serialize)]
pub struct FileDetailSchema {
    pub id: i64,
    pub path: String,
    pub mime: Option<String>,
    pub ext: Option<String>,
    pub size_bytes: Option<i64>,
    pub sha256: Option<String>,
    pub added_at: Option<String>,
}

#[derive(Serialize)]
pub struct IdentifierSchema {
    pub scheme: String,
    pub value: String,
}

#[derive(Serialize)]
pub struct AuthorSchema {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize)]
pub struct SeriesSchema {
    pub name: String,
    pub position: Option<f64>,
}

#[derive(Serialize)]
pub struct EditionSchema {
    pub id: i64,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub publisher: Option<String>,
    pub pub_year: Option<i32>,
    pub pages: Option<i32>,
    pub language: Option<String>,
    pub format: Option<String>,
    pub cover_url: Option<String>,
    pub rating: Option<f64>,
    pub read_status: String,
    pub created_at: Option<String>,
}

#[derive(Serialize)]
pub struct BookListItem {
    pub edition: EditionSchema,
    pub work_title: String,
    pub authors: Vec<AuthorSchema>,
    pub files: Vec<FileSchema>,
    pub identifiers: Vec<IdentifierSchema>,
    pub tags: Vec<String>,
    pub series: Option<SeriesSchema>,
}

#[derive(Serialize)]
pub struct PaginatedBooks {
    pub total: i64,
    pub limit: usize,
    pub offset: usize,
    pub items: Vec<BookListItem>,
}

pub async fn list_books(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    query: Result<Query<ListBooksQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<PaginatedBooks>, ApiError> {
    let Query(q) = query.map_err(|_| ApiError::unprocessable("Parâmetros de busca inválidos"))?;
    if q.limit < 1 || q.limit > 500 {
        return Err(ApiError::unprocessable("limit deve estar entre 1 e 500"));
    }
    if let Some(y) = q.year {
        if y < 0 {
            return Err(ApiError::unprocessable("year deve ser >= 0"));
        }
    }

    let filter = BookFilter {
        query: q.q,
        author: q.author,
        tag: q.tag,
        language: q.language,
        year: q.year,
        collection_id: q.collection_id,
        unfiled_only: q.unfiled_only,
        read_status: q.read_status,
        format: q.format,
        limit: q.limit,
        offset: q.offset,
    };

    let pool = state.pool.clone();
    let (total, rows) = tokio::task::spawn_blocking(move || {
        let repo = SqliteBookRepository::new(&pool);
        repo.list_books(&filter)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    // Fetch supplementary edition metadata (files, identifiers, authors, cover fallback)
    let pool2 = state.pool.clone();
    let edition_ids: Vec<i64> = rows.iter().map(|r| r.edition_id).collect();
    let details_map =
        tokio::task::spawn_blocking(move || -> Result<Vec<Option<EditionDetail>>, PortError> {
            let repo = SqliteBookRepository::new(&pool2);
            edition_ids.iter().map(|&id| repo.get_detail(id)).collect()
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))?
        .map_err(ApiError::from)?;

    let mut items = Vec::with_capacity(rows.len());
    for (row, detail_opt) in rows.into_iter().zip(details_map) {
        let (
            authors,
            files,
            identifiers,
            cover_url,
            series,
            subtitle,
            publisher,
            rating,
            read_status,
        ) = if let Some(d) = detail_opt {
            let authors = d
                .authors
                .into_iter()
                .enumerate()
                .map(|(idx, name)| AuthorSchema {
                    id: (idx as i64) + 1,
                    name,
                })
                .collect();
            let files = d
                .files
                .into_iter()
                .map(|f| FileSchema {
                    id: f.id,
                    path: redactor.path_str(&f.path),
                    mime: f.mime,
                })
                .collect();
            let identifiers: Vec<IdentifierSchema> = d
                .identifiers
                .into_iter()
                .map(|i| IdentifierSchema {
                    scheme: i.scheme,
                    value: i.value,
                })
                .collect();
            let fallback_cover = row.cover_url.clone().or_else(|| {
                identifiers
                    .iter()
                    .find(|i| {
                        matches!(
                            i.scheme.to_ascii_uppercase().as_str(),
                            "ISBN13" | "ISBN10" | "ISBN_13" | "ISBN_10"
                        )
                    })
                    .map(|i| format!("https://covers.openlibrary.org/b/isbn/{}-M.jpg", i.value))
            });
            let series = d.series.map(|name| SeriesSchema {
                name,
                position: d.series_position,
            });
            (
                authors,
                files,
                identifiers,
                fallback_cover,
                series,
                if d.subtitle.is_empty() {
                    None
                } else {
                    Some(d.subtitle)
                },
                d.publisher,
                d.rating,
                d.read_status,
            )
        } else {
            let files = row
                .file_path
                .as_deref()
                .map(|p| {
                    vec![FileSchema {
                        id: 0,
                        path: redactor.path_str(p),
                        mime: None,
                    }]
                })
                .unwrap_or_default();
            (
                Vec::new(),
                files,
                Vec::new(),
                row.cover_url.clone(),
                row.series.clone().map(|name| SeriesSchema {
                    name,
                    position: None,
                }),
                None,
                None,
                None,
                row.read_status.clone(),
            )
        };

        let tags: Vec<String> = row
            .tags
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        items.push(BookListItem {
            edition: EditionSchema {
                id: row.edition_id,
                title: Some(row.title.clone()),
                subtitle,
                publisher,
                pub_year: row.year,
                pages: row.pages,
                language: row.language,
                format: row.fmt,
                cover_url,
                rating,
                read_status,
                created_at: row.added_at,
            },
            work_title: row.title,
            authors,
            files,
            identifiers,
            tags,
            series,
        });
    }

    Ok(Json(PaginatedBooks {
        total,
        limit: q.limit,
        offset: q.offset,
        items,
    }))
}

#[derive(Serialize)]
pub struct WorkSchema {
    pub id: i64,
    pub title: String,
    pub language: Option<String>,
    pub description: Option<String>,
}

#[derive(Serialize)]
pub struct ProviderHitSchema {
    pub id: i64,
    pub provider: String,
    pub remote_id: Option<String>,
    pub score: Option<f64>,
    pub fetched_at: Option<String>,
}

#[derive(Serialize)]
pub struct ExternalRatingSchema {
    pub source: String,
    pub average: Option<f64>,
    pub count: Option<i64>,
    pub scale: Option<f64>,
    pub url: Option<String>,
    pub fetched_at: Option<String>,
}

#[derive(Serialize)]
pub struct MatchEventSchema {
    pub stage: String,
    pub provider: String,
    pub score: f64,
    pub accepted: bool,
    pub created_at: Option<String>,
}

#[derive(Serialize)]
pub struct BookDetailResponse {
    pub edition: EditionSchema,
    pub work: Option<WorkSchema>,
    pub authors: Vec<AuthorSchema>,
    pub identifiers: Vec<IdentifierSchema>,
    pub files: Vec<FileDetailSchema>,
    pub tags: Vec<String>,
    pub series: Option<SeriesSchema>,
    pub providers: Vec<ProviderHitSchema>,
    pub external_ratings: Vec<ExternalRatingSchema>,
    pub history: Vec<MatchEventSchema>,
}

fn map_detail_response(d: EditionDetail, redactor: &PathRedactor) -> BookDetailResponse {
    let authors = d
        .authors
        .into_iter()
        .enumerate()
        .map(|(i, name)| AuthorSchema {
            id: (i as i64) + 1,
            name,
        })
        .collect();
    let identifiers = d
        .identifiers
        .into_iter()
        .map(|i| IdentifierSchema {
            scheme: i.scheme,
            value: i.value,
        })
        .collect();
    let files = d
        .files
        .into_iter()
        .map(|f| FileDetailSchema {
            id: f.id,
            path: redactor.path_str(&f.path),
            mime: f.mime,
            ext: f.ext,
            size_bytes: f.size,
            sha256: f.sha256,
            added_at: f.added_at,
        })
        .collect();
    let providers = d
        .providers
        .into_iter()
        .enumerate()
        .map(|(idx, p)| ProviderHitSchema {
            id: (idx as i64) + 1,
            provider: p.provider,
            remote_id: p.remote_id,
            score: p.score,
            fetched_at: p.fetched_at,
        })
        .collect();
    let external_ratings = d
        .external_ratings
        .into_iter()
        .map(|r| ExternalRatingSchema {
            source: r.source,
            average: r.average,
            count: r.count,
            scale: r.scale,
            url: r.url,
            fetched_at: r.fetched_at,
        })
        .collect();
    let history = d
        .history
        .into_iter()
        .map(|h| MatchEventSchema {
            stage: h.stage,
            provider: h.provider,
            score: h.score.unwrap_or(0.0),
            accepted: h.accepted,
            created_at: h.created_at,
        })
        .collect();

    BookDetailResponse {
        edition: EditionSchema {
            id: d.edition_id,
            title: Some(d.title.clone()),
            subtitle: if d.subtitle.is_empty() {
                None
            } else {
                Some(d.subtitle)
            },
            publisher: d.publisher,
            pub_year: d.year,
            pages: d.pages,
            language: d.language.clone(),
            format: d.format,
            cover_url: None,
            rating: d.rating,
            read_status: d.read_status,
            created_at: None,
        },
        work: Some(WorkSchema {
            id: d.work_id,
            title: d.title,
            language: d.language,
            description: d.description,
        }),
        authors,
        identifiers,
        files,
        tags: d.tags,
        series: d.series.map(|name| SeriesSchema {
            name,
            position: d.series_position,
        }),
        providers,
        external_ratings,
        history,
    }
}

pub async fn get_book_detail(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    AxumPath(edition_id): AxumPath<i64>,
) -> Result<Json<BookDetailResponse>, ApiError> {
    let pool = state.pool.clone();
    let detail = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).get_detail(edition_id)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::not_found("Edição não encontrada"))?;

    Ok(Json(map_detail_response(detail, &redactor)))
}

#[derive(Deserialize)]
pub struct IdentifierIn {
    pub scheme: String,
    pub value: String,
}

#[derive(Deserialize)]
pub struct BookUpdateRequest {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub publisher: Option<String>,
    pub pub_year: Option<i32>,
    pub pages: Option<i32>,
    pub language: Option<String>,
    pub description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub rating: Option<Option<f64>>,
    pub read_status: Option<String>,
    pub authors: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub identifiers: Option<Vec<IdentifierIn>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub series: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub series_position: Option<Option<f64>>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn update_book(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    AxumPath(edition_id): AxumPath<i64>,
    Json(body): Json<BookUpdateRequest>,
) -> Result<Json<BookDetailResponse>, ApiError> {
    if let Some(Some(r)) = body.rating {
        if !(0.0..=5.0).contains(&r) {
            return Err(ApiError::unprocessable("rating deve estar entre 0 e 5"));
        }
    }
    if let Some(ref rs) = body.read_status {
        if !matches!(rs.as_str(), "unread" | "read") {
            return Err(ApiError::unprocessable("read_status inválido"));
        }
    }

    let patch = BookPatch {
        title: body.title,
        subtitle: body.subtitle,
        publisher: body.publisher,
        pub_year: body.pub_year,
        pages: body.pages,
        language: body.language,
        description: body.description,
        rating: body.rating,
        read_status: body.read_status,
        authors: body.authors,
        tags: body.tags,
        identifiers: body
            .identifiers
            .map(|v| v.into_iter().map(|i| (i.scheme, i.value)).collect()),
        series: body.series,
        series_position: body.series_position,
    };

    let pool = state.pool.clone();
    let detail = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).update_edition(edition_id, &patch)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(map_detail_response(detail, &redactor)))
}

#[derive(Deserialize)]
pub struct DeleteBookQuery {
    #[serde(default = "default_true")]
    pub delete_files: bool,
    #[serde(default)]
    pub delete_disk: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize)]
pub struct BookDeleteResponse {
    pub status: &'static str,
    pub edition_id: i64,
    pub deleted_files: usize,
    pub deleted_disk_files: usize,
    pub deleted_work: bool,
    pub disk_errors: Vec<String>,
}

/// Catalogue SHA-256 of the files of `edition_ids`, read BEFORE the rows are deleted (S-B).
pub fn catalogued_shas(
    pool: &mai_db::DbPool,
    edition_ids: &[i64],
) -> std::collections::HashMap<String, Option<String>> {
    let mut out = std::collections::HashMap::new();
    for id in edition_ids {
        let rows = pool.read(|conn| {
            let mut stmt = conn
                .prepare("SELECT path, sha256 FROM file WHERE edition_id = ?1")
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map([id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(rows)
        });
        out.extend(rows.unwrap_or_default());
    }
    out
}

/// Turns the per-candidate results into the response fields; refusals are logged without paths.
pub fn report_disk_results(
    results: Vec<(String, Result<(), mai_runtime::RuntimeError>)>,
    redactor: &PathRedactor,
) -> (usize, Vec<String>) {
    let mut deleted = 0usize;
    let mut disk_errors = Vec::new();
    for (raw, r) in results {
        match r {
            Ok(()) => deleted += 1,
            Err(err) => {
                eprintln!(
                    "{}",
                    json!({"level":"WARN","event":"delete_disk_refused","code":err.sanitized_code()})
                );
                disk_errors.push(format!(
                    "{}: {}",
                    redactor.path_str(&raw),
                    err.sanitized_code()
                ));
            }
        }
    }
    (deleted, disk_errors)
}

type DiskResults = Vec<(String, Result<(), mai_runtime::RuntimeError>)>;

/// S-B: catalogue commit + physical unlink under the SAME operation lock the organizer and the
/// ingestion use. The candidates are bound to the removed rows (path + catalogue SHA-256 read in
/// the same critical section, BEFORE the commit); the commit precedes `unlinkat`; a missing or
/// divergent identity preserves the file. Blocking: call through `spawn_blocking`.
fn delete_editions_locked(
    state: &AppState,
    edition_ids: &[i64],
    delete_disk: bool,
) -> Result<((usize, usize), DiskResults), PortError> {
    // Notice: MAI_ALLOW_UNRESTRICTED_DELETE_DISK is ignored in network profile (REQ12)
    let roots = state.cfg.delete_disk_roots();
    let pool = state.pool.clone();
    mai_runtime::disk_delete::delete_catalogued_locked(&state.op_lock, &roots, delete_disk, || {
        let shas = if delete_disk {
            catalogued_shas(&pool, edition_ids)
        } else {
            Default::default()
        };
        let (count, paths) = SqliteBookRepository::new(&pool).delete_editions(edition_ids)?;
        let n = paths.len();
        let candidates = paths
            .into_iter()
            .map(|p| mai_runtime::disk_delete::DeleteCandidate {
                sha256: shas.get(&p).cloned().flatten(),
                path: p,
            })
            .collect();
        Ok(((count, n), candidates))
    })
}

pub async fn delete_book(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    AxumPath(edition_id): AxumPath<i64>,
    Query(q): Query<DeleteBookQuery>,
) -> Result<Json<BookDeleteResponse>, ApiError> {
    if q.delete_disk && !q.delete_files {
        return Err(ApiError::bad_request(
            "delete_disk requer delete_files=true",
        ));
    }

    let st = state.clone();
    let delete_disk = q.delete_disk;
    let ((deleted_count, deleted_files), results) = tokio::task::spawn_blocking(move || {
        delete_editions_locked(&st, &[edition_id], delete_disk)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    if deleted_count == 0 {
        return Err(ApiError::not_found("Edição não encontrada"));
    }
    let (deleted_disk_files, disk_errors) = report_disk_results(results, &redactor);

    Ok(Json(BookDeleteResponse {
        status: "deleted",
        edition_id,
        deleted_files,
        deleted_disk_files,
        deleted_work: true,
        disk_errors,
    }))
}

#[derive(Deserialize)]
pub struct BulkDeleteRequest {
    pub edition_ids: Vec<i64>,
    #[serde(default)]
    pub delete_disk: bool,
}

pub async fn bulk_delete_books(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Json(body): Json<BulkDeleteRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let st = state.clone();
    let ids = body.edition_ids;
    let delete_disk = body.delete_disk;
    let ((deleted, _), results) =
        tokio::task::spawn_blocking(move || delete_editions_locked(&st, &ids, delete_disk))
            .await
            .map_err(|_| ApiError::internal("Erro interno"))?
            .map_err(ApiError::from)?;
    let (deleted_files, disk_errors) = report_disk_results(results, &redactor);

    Ok(Json(json!({
        "deleted": deleted,
        "deleted_files": deleted_files,
        "disk_errors": disk_errors
    })))
}

#[derive(Deserialize)]
pub struct BulkUpdateRequest {
    pub edition_ids: Vec<i64>,
    pub tags: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub merge_tags: bool,
    pub read_status: Option<String>,
    pub rating: Option<f64>,
    #[serde(default)]
    pub rating_set: bool,
}

pub async fn bulk_update_books(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    Json(body): Json<BulkUpdateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if body.rating_set {
        if let Some(r) = body.rating {
            if !(0.0..=5.0).contains(&r) {
                return Err(ApiError::unprocessable("rating deve estar entre 0 e 5"));
            }
        }
    }
    if let Some(ref rs) = body.read_status {
        if !matches!(rs.as_str(), "unread" | "read") {
            return Err(ApiError::unprocessable("read_status inválido"));
        }
    }

    let bulk = BulkUpdate {
        edition_ids: body.edition_ids,
        tags: body.tags,
        merge_tags: body.merge_tags,
        read_status: body.read_status,
        rating: body.rating,
        rating_set: body.rating_set,
    };

    let pool = state.pool.clone();
    let updated = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).update_editions_bulk(&bulk)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(json!({ "updated": updated })))
}

pub async fn get_stats(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
) -> Result<Json<mai_core::domain::LibraryStats>, ApiError> {
    let pool = state.pool.clone();
    let pph = state.cfg.reading_pages_per_hour;
    let stats = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).get_library_stats(pph)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(stats))
}

pub async fn list_collections(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
) -> Result<Json<mai_core::domain::CollectionsSummary>, ApiError> {
    let pool = state.pool.clone();
    let summary =
        tokio::task::spawn_blocking(move || SqliteBookRepository::new(&pool).list_collections())
            .await
            .map_err(|_| ApiError::internal("Erro interno"))?
            .map_err(ApiError::from)?;

    Ok(Json(summary))
}

#[derive(Deserialize)]
pub struct CreateCollectionRequest {
    pub name: String,
    pub parent_id: Option<i64>,
}

pub async fn create_collection(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    Json(body): Json<CreateCollectionRequest>,
) -> Result<(StatusCode, Json<mai_core::domain::CollectionRow>), ApiError> {
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("Nome da coleção não pode ser vazio"));
    }
    let pool = state.pool.clone();
    let row = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).create_collection(&body.name, body.parent_id)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Deserialize)]
pub struct RenameCollectionRequest {
    pub name: String,
}

pub async fn rename_collection(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    AxumPath(collection_id): AxumPath<i64>,
    Json(body): Json<RenameCollectionRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("Nome da coleção não pode ser vazio"));
    }
    let pool = state.pool.clone();
    tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).rename_collection(collection_id, &body.name)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(json!({ "status": "updated", "id": collection_id })))
}

pub async fn delete_collection(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    AxumPath(collection_id): AxumPath<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let pool = state.pool.clone();
    let deleted = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).delete_collection(collection_id)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(json!({ "status": "deleted", "deleted": deleted })))
}

#[derive(Deserialize)]
pub struct CollectionItemsRequest {
    pub edition_ids: Vec<i64>,
}

pub async fn add_collection_items(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    AxumPath(collection_id): AxumPath<i64>,
    Json(body): Json<CollectionItemsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let pool = state.pool.clone();
    let count = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).add_collection_items(collection_id, &body.edition_ids)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(json!({ "added": count })))
}

pub async fn remove_collection_items(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
    AxumPath(collection_id): AxumPath<i64>,
    Json(body): Json<CollectionItemsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let pool = state.pool.clone();
    let count = tokio::task::spawn_blocking(move || {
        SqliteBookRepository::new(&pool).remove_collection_items(collection_id, &body.edition_ids)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    Ok(Json(json!({ "removed": count })))
}
