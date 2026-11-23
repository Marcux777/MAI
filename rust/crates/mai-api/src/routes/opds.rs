use std::path::Path;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::Writer;
use rusqlite::params;
use serde::Deserialize;

use mai_core::ports::PortError;
use mai_db::time::normalize_timestamp_opt;
use mai_runtime::open_regular_in_roots;

use crate::middleware::{RequireOpdsCatalogAuth, RequireOpdsFileAuth};
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct OpdsCatalogQuery {
    #[serde(default = "default_page")]
    pub page: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_page() -> usize {
    1
}
fn default_limit() -> usize {
    50
}

struct OpdsFileInfo {
    id: i64,
    mime: Option<String>,
    size_bytes: Option<i64>,
}

struct OpdsEdition {
    id: i64,
    title: String,
    publisher: Option<String>,
    pub_year: Option<i32>,
    language: Option<String>,
    cover_url: Option<String>,
    updated_at: String,
    authors: Vec<String>,
    files: Vec<OpdsFileInfo>,
}

pub async fn opds_catalog(
    _auth: RequireOpdsCatalogAuth,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<OpdsCatalogQuery>,
) -> Result<impl IntoResponse, ApiError> {
    if q.page < 1 || q.limit < 1 || q.limit > 200 {
        return Err(ApiError::unprocessable("Parâmetros de paginação inválidos"));
    }

    let host_hdr = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:8000")
        .to_string();
    let scheme = if state.cfg.behind_tls_proxy {
        "https"
    } else {
        "http"
    };
    let base_url = format!("{scheme}://{host_hdr}");

    let pool = state.pool.clone();
    let page = q.page;
    let limit = q.limit;

    let (total, editions) = tokio::task::spawn_blocking(move || -> Result<(usize, Vec<OpdsEdition>), ApiError> {
        pool.read(|conn| {
            let total: i64 = conn
                .query_row("SELECT COUNT(*) FROM edition", [], |r| r.get(0))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let total_usize = total.max(0) as usize;
            let offset = (page - 1) * limit;
            if total_usize > 0 && offset >= total_usize {
                return Err(PortError::NotFound("Página fora do intervalo".to_string()));
            }

            let mut stmt = conn
                .prepare(
                    "SELECT e.id, COALESCE(e.title, w.title, ''), e.publisher, e.pub_year, e.language, e.cover_url, \
                     COALESCE(e.updated_at, e.created_at), e.work_id \
                     FROM edition e JOIN work w ON w.id = e.work_id \
                     ORDER BY e.created_at DESC LIMIT ?1 OFFSET ?2",
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(params![limit as i64, offset as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<i32>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, i64>(7)?,
                    ))
                })
                .map_err(|e| PortError::Storage(e.to_string()))?;

            let mut out = Vec::new();
            for row in rows {
                let (ed_id, title, publisher, pub_year, language, cover_url, updated_raw, work_id) =
                    row.map_err(|e| PortError::Storage(e.to_string()))?;

                let mut astmt = conn
                    .prepare(
                        "SELECT a.name FROM author a \
                         JOIN work_author wa ON wa.author_id = a.id \
                         WHERE wa.work_id = ?1 ORDER BY a.id ASC",
                    )
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                let authors: Vec<String> = astmt
                    .query_map(params![work_id], |r| r.get(0))
                    .map_err(|e| PortError::Storage(e.to_string()))?
                    .filter_map(Result::ok)
                    .collect();

                let mut fstmt = conn
                    .prepare("SELECT id, mime, size_bytes FROM file WHERE edition_id = ?1 ORDER BY id ASC")
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                let files: Vec<OpdsFileInfo> = fstmt
                    .query_map(params![ed_id], |r| {
                        Ok(OpdsFileInfo {
                            id: r.get(0)?,
                            mime: r.get(1)?,
                            size_bytes: r.get(2)?,
                        })
                    })
                    .map_err(|e| PortError::Storage(e.to_string()))?
                    .filter_map(Result::ok)
                    .collect();

                let updated_at = normalize_timestamp_opt(updated_raw)
                    .unwrap_or_else(mai_db::time::now_utc_iso);

                out.push(OpdsEdition {
                    id: ed_id,
                    title,
                    publisher,
                    pub_year,
                    language,
                    cover_url,
                    updated_at,
                    authors,
                    files,
                });
            }
            Ok((total_usize, out))
        })
        .map_err(ApiError::from)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    let last_page = if total == 0 { 1 } else { total.div_ceil(limit) };

    let mut writer = Writer::new(Vec::new());
    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|_| ApiError::internal("Falha XML"))?;

    let mut feed = BytesStart::new("feed");
    feed.push_attribute(("xmlns", "http://www.w3.org/2005/Atom"));
    writer
        .write_event(Event::Start(feed))
        .map_err(|_| ApiError::internal("Falha XML"))?;

    write_text_elem(&mut writer, "id", &format!("urn:mai:catalog:{page}"))?;
    write_text_elem(&mut writer, "title", "MAI — Catálogo OPDS")?;
    write_text_elem(&mut writer, "updated", &mai_db::time::now_utc_iso())?;

    write_link(
        &mut writer,
        "self",
        &format!("{base_url}/opds/catalog?page={page}&limit={limit}"),
        None,
        None,
    )?;
    write_link(
        &mut writer,
        "start",
        &format!("{base_url}/opds/catalog?page=1&limit={limit}"),
        None,
        None,
    )?;
    if page > 1 {
        write_link(
            &mut writer,
            "previous",
            &format!("{base_url}/opds/catalog?page={}&limit={limit}", page - 1),
            None,
            None,
        )?;
    }
    if page < last_page {
        write_link(
            &mut writer,
            "next",
            &format!("{base_url}/opds/catalog?page={}&limit={limit}", page + 1),
            None,
            None,
        )?;
    }

    for ed in editions {
        writer
            .write_event(Event::Start(BytesStart::new("entry")))
            .map_err(|_| ApiError::internal("Falha XML"))?;
        write_text_elem(&mut writer, "id", &format!("urn:mai:edition:{}", ed.id))?;
        write_text_elem(&mut writer, "title", &ed.title)?;
        write_text_elem(&mut writer, "updated", &ed.updated_at)?;
        for author in ed.authors {
            writer
                .write_event(Event::Start(BytesStart::new("author")))
                .map_err(|_| ApiError::internal("Falha XML"))?;
            write_text_elem(&mut writer, "name", &author)?;
            writer
                .write_event(Event::End(BytesEnd::new("author")))
                .map_err(|_| ApiError::internal("Falha XML"))?;
        }

        let mut summary_parts = Vec::new();
        if let Some(ref pub_name) = ed.publisher {
            if !pub_name.is_empty() {
                summary_parts.push(format!("Publisher: {pub_name}"));
            }
        }
        if let Some(y) = ed.pub_year {
            summary_parts.push(format!("Year: {y}"));
        }
        if let Some(ref lang) = ed.language {
            if !lang.is_empty() {
                summary_parts.push(format!("Language: {lang}"));
            }
        }
        let summary_text = if summary_parts.is_empty() {
            "Entrada MAI".to_string()
        } else {
            summary_parts.join(", ")
        };
        let mut content = BytesStart::new("content");
        content.push_attribute(("type", "text"));
        writer
            .write_event(Event::Start(content))
            .map_err(|_| ApiError::internal("Falha XML"))?;
        writer
            .write_event(Event::Text(BytesText::new(&summary_text)))
            .map_err(|_| ApiError::internal("Falha XML"))?;
        writer
            .write_event(Event::End(BytesEnd::new("content")))
            .map_err(|_| ApiError::internal("Falha XML"))?;

        if let Some(ref cover) = ed.cover_url {
            write_link(
                &mut writer,
                "http://opds-spec.org/image",
                cover,
                Some("image/jpeg"),
                None,
            )?;
        }
        for f in ed.files {
            // Never expose disk paths in OPDS catalog (O2)
            let href = format!("{base_url}/opds/file/{}", f.id);
            let mime = f.mime.as_deref().unwrap_or("application/octet-stream");
            let len_str = f.size_bytes.filter(|&s| s > 0).map(|s| s.to_string());
            write_link(
                &mut writer,
                "http://opds-spec.org/acquisition",
                &href,
                Some(mime),
                len_str.as_deref(),
            )?;
        }

        writer
            .write_event(Event::End(BytesEnd::new("entry")))
            .map_err(|_| ApiError::internal("Falha XML"))?;
    }

    writer
        .write_event(Event::End(BytesEnd::new("feed")))
        .map_err(|_| ApiError::internal("Falha XML"))?;

    let xml_bytes = writer.into_inner();
    let mut resp = (StatusCode::OK, xml_bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/atom+xml;profile=opds-catalog;kind=acquisition"),
    );
    Ok(resp)
}

fn write_text_elem(writer: &mut Writer<Vec<u8>>, tag: &str, text: &str) -> Result<(), ApiError> {
    writer
        .write_event(Event::Start(BytesStart::new(tag)))
        .map_err(|_| ApiError::internal("Falha XML"))?;
    writer
        .write_event(Event::Text(BytesText::new(text)))
        .map_err(|_| ApiError::internal("Falha XML"))?;
    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|_| ApiError::internal("Falha XML"))?;
    Ok(())
}

fn write_link(
    writer: &mut Writer<Vec<u8>>,
    rel: &str,
    href: &str,
    mime: Option<&str>,
    length: Option<&str>,
) -> Result<(), ApiError> {
    let mut link = BytesStart::new("link");
    link.push_attribute(("rel", rel));
    link.push_attribute(("href", href));
    if let Some(m) = mime {
        link.push_attribute(("type", m));
    }
    if let Some(l) = length {
        link.push_attribute(("length", l));
    }
    writer
        .write_event(Event::Empty(link))
        .map_err(|_| ApiError::internal("Falha XML"))?;
    Ok(())
}

pub async fn opds_file(
    _auth: RequireOpdsFileAuth,
    State(state): State<AppState>,
    AxumPath(file_id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let pool = state.pool.clone();
    let all_roots = state
        .roots
        .source_roots
        .iter()
        .chain(&state.roots.organizer_roots)
        .cloned()
        .collect::<Vec<_>>();

    let (file, mime, filename) = tokio::task::spawn_blocking(
        move || -> Result<(std::fs::File, String, String), ApiError> {
            let row: Option<(String, Option<String>)> = pool
                .read(|conn| {
                    use rusqlite::OptionalExtension;
                    conn.query_row(
                        "SELECT path, mime FROM file WHERE id = ?1 LIMIT 1",
                        params![file_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| PortError::Storage(e.to_string()))
                })
                .map_err(ApiError::from)?;

            let Some((path_str, mime_opt)) = row else {
                return Err(ApiError::not_found("Arquivo não encontrado"));
            };

            let target = Path::new(&path_str);
            // Anchored open without symlinks + fstat S_ISREG, reading directly from opened File
            let (file, _ident) =
                open_regular_in_roots(&all_roots, target).map_err(|e| match e {
                    mai_runtime::RuntimeError::NotFound => {
                        ApiError::not_found("Arquivo não encontrado")
                    }
                    other => ApiError::from(other),
                })?;

            let fname = target
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("book.bin")
                .to_string();
            let mime = mime_opt.unwrap_or_else(|| "application/octet-stream".to_string());
            Ok((file, mime, fname))
        },
    )
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;

    let mut resp = (
        StatusCode::OK,
        Body::from_stream(tokio_util::io::ReaderStream::new(
            tokio::fs::File::from_std(file),
        )),
    )
        .into_response();
    if let Ok(ct) = HeaderValue::from_str(&mime) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    let disp = format!("attachment; filename=\"{}\"", filename.replace('"', "_"));
    if let Ok(cd) = HeaderValue::from_str(&disp) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}
