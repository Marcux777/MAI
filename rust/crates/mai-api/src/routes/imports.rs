use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{FromRequest, Multipart, Request, State};
use futures::StreamExt;
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use mai_runtime::ingest::ingest_file_blocking;
use mai_runtime::queue::TASK_KIND_IMPORT_SCAN;
use mai_runtime::watcher::SUPPORTED_EXTENSIONS;
use mai_runtime::{open_regular_in_roots, StagedUploadFile};

use crate::middleware::{Redactor, RequireAdminAuth};
use crate::security::ApiError;
use crate::state::AppState;

#[derive(Deserialize)]
pub struct ImportRequest {
    pub paths: Option<Vec<String>>,
}

#[derive(Serialize)]
pub struct ImportResponse {
    pub status: &'static str,
    pub paths: Vec<String>,
    pub task_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct WatchRequest {
    pub paths: Option<Vec<String>>,
}

#[derive(Serialize)]
pub struct WatchResponse {
    pub status: &'static str,
    pub watching: bool,
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct UploadResponse {
    pub status: &'static str,
    pub file_id: i64,
    pub edition_id: Option<i64>,
    pub path: String,
}

/// Parity with `src/mai/api/routes/imports.py:38-44`.
pub fn sanitize_filename(raw: Option<&str>) -> String {
    let name = raw
        .and_then(|s| Path::new(s.trim()).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if name.is_empty() {
        return "upload.bin".to_string();
    }
    let no_nul = name.replace('\0', "");
    let replaced: String = no_nul
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        return "upload.bin".to_string();
    }
    trimmed.chars().take(180).collect()
}

/// Blocking (`stat`/`open`): always call through `spawn_blocking` (S-G).
fn resolve_authorized_source_paths(
    roots: &mai_runtime::AuthorizedRoots,
    default_paths: &[PathBuf],
    payload_paths: Option<Vec<String>>,
) -> Result<Vec<PathBuf>, ApiError> {
    let raw_paths: Vec<PathBuf> = match payload_paths {
        Some(v) if !v.is_empty() => v.into_iter().map(PathBuf::from).collect(),
        _ => default_paths.to_vec(),
    };
    if raw_paths.is_empty() {
        return Err(ApiError::bad_request(
            "Nenhum caminho informado para importação",
        ));
    }

    let mut out = Vec::with_capacity(raw_paths.len());
    for p in raw_paths {
        let (root, rel) = roots.validate_source_path(&p).map_err(ApiError::from)?;
        if p.is_dir() {
            mai_runtime::fs_anchored::open_dir_anchored(root, &rel, false)
                .map_err(ApiError::from)?;
        } else {
            open_regular_in_roots(&roots.source_roots, &p).map_err(ApiError::from)?;
        }
        if !p.exists() {
            return Err(ApiError::bad_request("Caminho inexistente"));
        }
        out.push(p);
    }
    Ok(out)
}

async fn resolve_paths_blocking(
    state: &AppState,
    payload_paths: Option<Vec<String>>,
) -> Result<Vec<PathBuf>, ApiError> {
    let roots = state.roots.clone();
    let defaults = state.cfg.watch_paths.clone();
    tokio::task::spawn_blocking(move || {
        resolve_authorized_source_paths(&roots, &defaults, payload_paths)
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
}

pub async fn scan(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Json(body): Json<ImportRequest>,
) -> Result<(StatusCode, Json<ImportResponse>), ApiError> {
    let resolved = resolve_paths_blocking(&state, body.paths).await?;
    let path_strings: Vec<String> = resolved
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let payload_json = json!({ "paths": &path_strings }).to_string();

    let queue = state.task_queue.clone();
    let task = tokio::task::spawn_blocking(move || {
        queue.enqueue(TASK_KIND_IMPORT_SCAN, Some(&payload_json))
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))?
    .map_err(ApiError::from)?;

    let out_paths: Vec<String> = path_strings.iter().map(|p| redactor.path_str(p)).collect();

    Ok((
        StatusCode::ACCEPTED,
        Json(ImportResponse {
            status: "queued",
            paths: out_paths,
            task_id: Some(task.id),
        }),
    ))
}

pub async fn start_watch(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    Json(body): Json<WatchRequest>,
) -> Result<Json<WatchResponse>, ApiError> {
    let resolved = resolve_paths_blocking(&state, body.paths).await?;
    let started = if let Some(w) = state.watcher.clone() {
        let (paths, roots) = (resolved.clone(), state.roots.clone());
        tokio::task::spawn_blocking(move || w.start(&paths, &roots))
            .await
            .map_err(|_| ApiError::internal("Erro interno"))?
            .map_err(ApiError::from)?
    } else {
        false
    };
    let out_paths = resolved
        .iter()
        .map(|p| redactor.path_str(&p.to_string_lossy()))
        .collect();
    Ok(Json(WatchResponse {
        status: if started { "started" } else { "running" },
        watching: true,
        paths: out_paths,
    }))
}

pub async fn stop_watch(
    _auth: RequireAdminAuth,
    State(state): State<AppState>,
) -> Result<Json<WatchResponse>, ApiError> {
    let was_running = state.watcher.as_ref().is_some_and(|w| w.is_running());
    if let Some(ref w) = state.watcher {
        w.stop();
    }
    Ok(Json(WatchResponse {
        status: if was_running { "stopped" } else { "idle" },
        watching: false,
        paths: Vec::new(),
    }))
}

/// Explicit multipart limits (S-G): the body ceiling alone leaves parts/headers unbounded.
const MAX_MULTIPART_PARTS: usize = 4;
const MAX_FIELD_NAME_BYTES: usize = 64;
const MAX_FILE_NAME_BYTES: usize = 255;
const MAX_CONTENT_TYPE_BYTES: usize = 128;

pub(crate) fn check_part_limits(
    index: usize,
    field: &axum::extract::multipart::Field<'_>,
) -> Result<(), ApiError> {
    if index > MAX_MULTIPART_PARTS {
        return Err(ApiError::payload_too_large("Partes multipart demais"));
    }
    if field.name().is_some_and(|n| n.len() > MAX_FIELD_NAME_BYTES)
        || field
            .file_name()
            .is_some_and(|n| n.len() > MAX_FILE_NAME_BYTES)
        || field
            .content_type()
            .is_some_and(|n| n.len() > MAX_CONTENT_TYPE_BYTES)
    {
        return Err(ApiError::payload_too_large(
            "Cabeçalho multipart excede o limite",
        ));
    }
    Ok(())
}

/// S-G: ceiling for the header block of EACH multipart part (from the boundary line to the blank
/// line), enforced WHILE the body is read: multer buffers a whole header block before any field
/// check, bounded only by the body limit. Parts after the file are covered as well.
pub(crate) const MAX_PART_HEADER_BYTES: usize = 1024;

/// Set by the body scanner when a header block exceeds [`MAX_PART_HEADER_BYTES`].
#[derive(Clone, Default)]
pub struct HeaderCap(Arc<AtomicBool>);

impl HeaderCap {
    /// 413 if the cap tripped (the read error comes from it), otherwise `fallback`.
    pub fn reject(&self, fallback: ApiError) -> ApiError {
        if self.0.load(Ordering::SeqCst) {
            ApiError::payload_too_large("Cabeçalho multipart excede o limite")
        } else {
            fallback
        }
    }
}

/// RFC 2046 §5.1.1: a boundary has 1..=70 characters. Longer ones are refused (multer has no
/// such limit, so it would otherwise accept framings the scanner was never given).
const MAX_BOUNDARY_BYTES: usize = 70;

#[derive(Clone, Copy, PartialEq)]
enum ScanState {
    /// multer `FindingFirstBoundary`: `--<boundary>` anywhere (a preamble is allowed).
    First,
    /// part data: the next delimiter is `\r\n--<boundary>`.
    Body,
    /// right after a delimiter: `--` closes the stream, else transport padding + CRLF.
    AfterDelim,
    AfterDash,
    Padding,
    WantLf,
    /// header block (multer `read_until("\r\n\r\n")` from here).
    Headers,
    Done,
}

/// Streaming scanner that mirrors multer 3.1.0's framing stages and counts, per part, every byte
/// from the end of a delimiter to the end of the header block (padding + CRLF + headers).
struct HeaderScanner {
    delim: Vec<u8>,
    fail: Vec<usize>,
    first_fail: Vec<usize>,
    matched: usize,
    state: ScanState,
    header_len: usize,
    tail: u32,
    cap: HeaderCap,
}

fn kmp_table(p: &[u8]) -> Vec<usize> {
    let mut fail = vec![0usize; p.len()];
    let mut k = 0;
    for i in 1..p.len() {
        while k > 0 && p[i] != p[k] {
            k = fail[k - 1];
        }
        if p[i] == p[k] {
            k += 1;
        }
        fail[i] = k;
    }
    fail
}

impl HeaderScanner {
    fn new(boundary: &str, cap: HeaderCap) -> Self {
        let delim: Vec<u8> = [b"\r\n--".as_slice(), boundary.as_bytes()].concat();
        Self {
            fail: kmp_table(&delim),
            first_fail: kmp_table(&delim[2..]),
            delim,
            matched: 0,
            state: ScanState::First,
            header_len: 0,
            tail: 0,
            cap,
        }
    }

    fn feed(&mut self, chunk: &[u8]) -> Result<(), ()> {
        let mut i = 0;
        while i < chunk.len() {
            match self.state {
                ScanState::Done => return Ok(()),
                ScanState::First | ScanState::Body => {
                    let (pat, fail) = if self.state == ScanState::First {
                        (&self.delim[2..], &self.first_fail)
                    } else {
                        (&self.delim[..], &self.fail)
                    };
                    if self.matched == 0 {
                        // fast path: skip to the first byte of the pattern
                        match chunk[i..].iter().position(|&b| b == pat[0]) {
                            Some(p) => i += p,
                            None => return Ok(()),
                        }
                    }
                    let b = chunk[i];
                    i += 1;
                    while self.matched > 0 && b != pat[self.matched] {
                        self.matched = fail[self.matched - 1];
                    }
                    if b == pat[self.matched] {
                        self.matched += 1;
                    }
                    if self.matched == pat.len() {
                        self.matched = 0;
                        self.header_len = 0;
                        self.state = ScanState::AfterDelim;
                    }
                }
                _ => {
                    let b = chunk[i];
                    i += 1;
                    self.header_len += 1;
                    if self.header_len > MAX_PART_HEADER_BYTES {
                        self.cap.0.store(true, Ordering::SeqCst);
                        return Err(());
                    }
                    self.state = match (self.state, b) {
                        (ScanState::AfterDelim, b'-') => ScanState::AfterDash,
                        (ScanState::AfterDash, b'-') => ScanState::Done,
                        (ScanState::AfterDelim | ScanState::AfterDash | ScanState::Padding, b'\r') => {
                            ScanState::WantLf
                        }
                        (ScanState::WantLf, b'\n') => {
                            self.tail = 0;
                            ScanState::Headers
                        }
                        (ScanState::Headers, _) => {
                            self.tail = (self.tail << 8) | u32::from(b);
                            if self.tail == 0x0d0a_0d0a {
                                ScanState::Body
                            } else {
                                ScanState::Headers
                            }
                        }
                        // padding (or an invalid framing that multer rejects): keep counting
                        _ => ScanState::Padding,
                    };
                }
            }
        }
        Ok(())
    }
}

/// S-G: the boundary is read with the SAME function and the SAME header the parser uses
/// (`multer::parse_boundary` on the first `Content-Type`, as axum does). Anything the scanner
/// cannot inspect unambiguously is REFUSED (never passed through): missing/non-UTF-8/repeated
/// `Content-Type`, not `multipart/form-data`, no boundary, a repeated `boundary` parameter, or a
/// boundary longer than 70 bytes.
fn multipart_boundary(req: &Request) -> Result<String, ApiError> {
    let refuse = || ApiError::bad_request("Multipart inválido");
    let mut all = req.headers().get_all(axum::http::header::CONTENT_TYPE).iter();
    let ct = all.next().and_then(|v| v.to_str().ok()).ok_or_else(refuse)?;
    if all.next().is_some() || boundary_params(ct) != 1 {
        return Err(refuse());
    }
    let boundary = multer::parse_boundary(ct).map_err(|_| refuse())?;
    if boundary.is_empty() || boundary.len() > MAX_BOUNDARY_BYTES {
        return Err(refuse());
    }
    Ok(boundary)
}

/// Number of `boundary` parameters (quoted strings are skipped, names compared
/// case-insensitively).
fn boundary_params(ct: &str) -> usize {
    let mut count = 0;
    let mut quoted = false;
    let mut escaped = false;
    let mut start = 0;
    let bytes = ct.as_bytes();
    for (i, &c) in bytes.iter().chain(std::iter::once(&b';')).enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                quoted = false;
            }
            continue;
        }
        if c == b'"' {
            quoted = true;
        } else if c == b';' {
            let param = &ct[start..i.min(ct.len())];
            if param
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("boundary"))
            {
                count += 1;
            }
            start = i + 1;
        }
    }
    count
}

/// `Multipart` whose body is ALWAYS scanned for the per-part header-block ceiling while it is
/// read; a framing the scanner cannot inspect is refused before any body byte is read.
pub struct CappedMultipart(pub Multipart, pub HeaderCap);

impl<S: Send + Sync> FromRequest<S> for CappedMultipart {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let cap = HeaderCap::default();
        let boundary = multipart_boundary(&req)?;
        let mut scanner = HeaderScanner::new(&boundary, cap.clone());
        let (parts, body) = req.into_parts();
        let stream = body.into_data_stream().map(move |r| {
            r.and_then(|chunk| match scanner.feed(&chunk) {
                Ok(()) => Ok(chunk),
                Err(()) => Err(axum::Error::new(std::io::Error::other(
                    "multipart header block too large",
                ))),
            })
        });
        let req = Request::from_parts(parts, Body::from_stream(stream));
        let mp = Multipart::from_request(req, state)
            .await
            .map_err(|_| ApiError::bad_request("Multipart inválido"))?;
        Ok(Self(mp, cap))
    }
}

/// Staged file plus its semaphore slot: both travel together into every blocking closure, so a
/// cancelled HTTP future can neither free the slot nor drop the file while the work that survives
/// the cancellation is still running (S-A/S-G).
struct UploadJob {
    file: StagedUploadFile,
    _permit: tokio::sync::OwnedSemaphorePermit,
    /// The staging-directory guard lives as long as any job that owns a partial.
    _staging: Arc<mai_runtime::fs_anchored::StagingDirLock>,
}

pub async fn upload(
    _auth: RequireAdminAuth,
    Redactor(redactor): Redactor,
    State(state): State<AppState>,
    CappedMultipart(mut multipart, cap): CappedMultipart,
) -> Result<(StatusCode, Json<UploadResponse>), ApiError> {
    // Fail closed: without this instance's guard of the staging directory there is no upload
    // (another booting instance could otherwise remove a live partial).
    let staging = state.staging.clone().ok_or_else(|| {
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "E_STAGING_UNAVAILABLE")
    })?;
    let permit = state
        .upload_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ApiError::internal("Semáforo de upload indisponível"))?;

    let max_bytes = state.cfg.max_upload_bytes;
    let upload_dir = state.cfg.upload_dir.clone();

    let mut staged: Option<UploadJob> = None;
    let mut final_name: Option<String> = None;
    let mut permit = Some(permit);
    let mut part_index = 0usize;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|_| cap.reject(ApiError::bad_request("Multipart inválido")))?
    {
        part_index += 1;
        // S-G: the limits apply to EVERY part of the envelope, also after the file; nothing is
        // published before the whole envelope was read.
        check_part_limits(part_index, &field)?;
        if field.name() != Some("file") {
            continue;
        }
        if staged.is_some() {
            return Err(ApiError::payload_too_large("Apenas um arquivo por envio"));
        }
        let sanitized = sanitize_filename(field.file_name());
        let ext = Path::new(&sanitized)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext.is_empty() {
            return Err(ApiError::bad_request("Arquivo sem extensão"));
        }
        if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
            return Err(ApiError::bad_request(format!(
                "Formato não suportado: .{ext}"
            )));
        }

        let unique_name = format!("{}_{}", Uuid::new_v4().simple(), sanitized);
        // S-A: the partial lives under a hidden `.part` name that the watcher and the scanners
        // ignore (unsupported extension); it only gets its final name in the publish step below.
        let staging_name = format!(".mai-upload-{}.part", Uuid::new_v4().simple());
        let guard = Arc::clone(&staging);
        // S-G: the slot moves into the FIRST blocking job and stays with the staged file until
        // its cleanup. S-E: missing directories are created by descriptor along a no-follow chain
        // (never through the raw path), so a symlinked ancestor is refused before any mkdir.
        let slot = permit
            .take()
            .ok_or_else(|| ApiError::internal("Erro interno"))?;
        let mut job = tokio::task::spawn_blocking(move || -> Result<UploadJob, ApiError> {
            // the partial is created in the LOCKED directory (descriptor of the guard)
            let file = guard
                .create_staged(&staging_name)
                .map_err(ApiError::from)?;
            let _ = mai_runtime::failpoints::check("upload_staging_create");
            Ok(UploadJob {
                file,
                _permit: slot,
                _staging: guard,
            })
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))??;

        let mut total_read = 0usize;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|_| cap.reject(ApiError::bad_request("Falha ao ler stream de upload")))?
        {
            total_read = total_read.saturating_add(chunk.len());
            if total_read > max_bytes {
                // Dropping the job removes only the partial (still hidden) via RAII.
                drop(job);
                return Err(ApiError::payload_too_large(
                    "Arquivo excede limite máximo de upload",
                ));
            }
            let bytes = chunk.to_vec();
            job = tokio::task::spawn_blocking(move || -> Result<UploadJob, ApiError> {
                job.file.write_all(&bytes).map_err(ApiError::from)?;
                Ok(job)
            })
            .await
            .map_err(|_| ApiError::internal("Erro interno"))??;
        }

        job = tokio::task::spawn_blocking(move || -> Result<UploadJob, ApiError> {
            job.file.sync_all().map_err(ApiError::from)?;
            Ok(job)
        })
        .await
        .map_err(|_| ApiError::internal("Erro interno"))??;

        final_name = Some(unique_name);
        staged = Some(job);
    }

    let Some(job) = staged else {
        return Err(ApiError::unprocessable("Campo 'file' obrigatório"));
    };
    let final_name = final_name.ok_or_else(|| ApiError::internal("Caminho ausente"))?;
    let target_path = upload_dir.join(&final_name);

    let pool = state.pool.clone();
    let roots = state.roots.clone();
    let op_lock = state.op_lock.clone();
    let extractor = state.extractor.clone();
    let providers = state.providers.clone();
    let status_tx = state.task_queue.status_sender();

    // Publication, ingestion and cleanup all run in ONE blocking job that owns the staged file
    // and the semaphore slot: dropping the HTTP future cannot cancel only a half of it, and the
    // cleanup never removes an inode the catalogue already references (S-A).
    let (outcome, final_path) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let UploadJob {
            file: mut sfile,
            _permit,
            _staging,
        } = job;
        let _ = mai_runtime::failpoints::check("upload_before_publish");
        sfile.publish(&final_name).map_err(ApiError::from)?;
        let _ = mai_runtime::failpoints::check("upload_after_publish_before_catalog");
        let prov_refs: Vec<&dyn mai_core::ports::MetadataProvider> =
            providers.iter().map(|p| p.as_ref()).collect();
        let outcome = match ingest_file_blocking(
            &pool,
            &roots,
            &op_lock,
            extractor.as_ref(),
            &prov_refs,
            &target_path,
            Some(&status_tx),
        ) {
            Ok(o) => o,
            Err(e) => {
                // The watcher may have ingested the published name meanwhile: never unlink an
                // inode the catalogue references. Decision AND removal happen under the lock.
                sfile.settle_under_lock(&op_lock, || catalogued_path(&pool, &target_path));
                return Err(ApiError::from(e));
            }
        };
        let mut retained = None;
        sfile.settle_under_lock(&op_lock, || {
            let r = pool.read(|conn| {
                conn.query_row(
                    "SELECT path FROM file WHERE id = ?1",
                    rusqlite::params![outcome.file_id],
                    |r| r.get::<_, String>(0),
                )
                .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
            });
            // Keep when this path is the retained one or referenced; on a read failure the DB
            // already committed: preserve. Otherwise (dedup) only this request's verified
            // duplicate inode is removed, still under the lock.
            let keep = match &r {
                Ok(fp) => Path::new(fp) == target_path || catalogued_path(&pool, &target_path),
                Err(_) => true,
            };
            retained = Some(r);
            keep
        });
        match retained.ok_or_else(|| ApiError::internal("Erro interno"))? {
            Ok(final_path) => Ok((outcome, final_path)),
            Err(error) => Err(ApiError::from(error)),
        }
    })
    .await
    .map_err(|_| ApiError::internal("Erro interno"))??;
    let _ = mai_runtime::failpoints::check("upload_after_catalog_before_response");

    Ok((
        StatusCode::CREATED,
        Json(UploadResponse {
            status: "ingested",
            file_id: outcome.file_id,
            edition_id: Some(outcome.edition_id),
            path: redactor.path_str(&final_path),
        }),
    ))
}

fn catalogued_path(pool: &mai_db::DbPool, path: &Path) -> bool {
    pool.read(|conn| {
        conn.query_row(
            "SELECT 1 FROM file WHERE path = ?1 LIMIT 1",
            rusqlite::params![path.to_string_lossy()],
            |_| Ok(()),
        )
        .map(|_| true)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(false),
            other => Err(mai_core::ports::PortError::Storage(other.to_string())),
        })
    })
    .unwrap_or(true) // unknown: preserve (never unlink on doubt)
}

#[cfg(test)]
mod header_scanner_tests {
    use super::*;

    fn run(boundary: &str, body: &[u8], step: usize) -> Result<(), ()> {
        let mut s = HeaderScanner::new(boundary, HeaderCap::default());
        for c in body.chunks(step) {
            s.feed(c)?;
        }
        Ok(())
    }

    fn part(b: &str, headers: &str, data: &[u8]) -> Vec<u8> {
        [format!("--{b}\r\n{headers}\r\n\r\n").as_bytes(), data, b"\r\n"].concat()
    }

    #[test]
    fn header_blocks_are_capped_with_any_fragmentation() {
        let b = "XyZ-boundary";
        let small = "Content-Disposition: form-data; name=\"a\"";
        let big = format!("{small}\r\nX-Pad: {}", "a".repeat(2000));
        let ok: Vec<u8> = [
            b"preamble ".as_slice(),
            &part(b, small, b"data with \r\n--XyZ-other inside"),
            &part(b, small, b"x"),
            format!("--{b}--\r\n").as_bytes(),
        ]
        .concat();
        let over_first = [part(b, &big, b"x"), format!("--{b}--\r\n").into_bytes()].concat();
        let over_after = [part(b, small, b"x"), part(b, &big, b"y")].concat();
        // a part with an EMPTY header line: multer looks for CRLFCRLF only after the CRLF that
        // follows the delimiter, so the block continues (and must keep being counted)
        let empty_then_long: Vec<u8> = [
            format!("--{b}\r\n\r\n").as_bytes(),
            "z".repeat(3000).as_bytes(),
        ]
        .concat();
        // padding after the delimiter is counted too
        let padded = [format!("--{b}").as_bytes(), " ".repeat(3000).as_bytes()].concat();
        for step in [1, 2, 3, 7, 4096] {
            assert!(run(b, &ok, step).is_ok(), "step {step}");
            assert!(run(b, &over_first, step).is_err(), "step {step}");
            assert!(run(b, &over_after, step).is_err(), "step {step}");
            assert!(run(b, &empty_then_long, step).is_err(), "step {step}");
            assert!(run(b, &padded, step).is_err(), "step {step}");
        }
    }

    #[test]
    fn boundary_parameters_are_counted_outside_quotes() {
        assert_eq!(boundary_params("multipart/form-data; boundary=a"), 1);
        assert_eq!(boundary_params("multipart/form-data; BOUNDARY=\"a;boundary=b\""), 1);
        assert_eq!(boundary_params("multipart/form-data; boundary=a; boundary=b"), 2);
        assert_eq!(boundary_params("multipart/form-data; charset=utf-8"), 0);
        assert_eq!(
            boundary_params("multipart/form-data; boundary=----WebKitFormBoundaryAbC"),
            1
        );
    }
}
