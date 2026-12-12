use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mai_core::domain::{Candidate, ExtractedMetadata, LocalMetadata, RuntimeStatusSnapshot, ScoredCandidate};
use mai_core::matching::{is_provisional_title, reconcile, score_candidate, REVIEW_MIN_SCORE};
use mai_core::ports::{FileExtractor, MetadataProvider, PortError};
use mai_core::text::{clean_remote, normalize};
use mai_db::fts::FtsIndexer;
use mai_db::time::now_utc_sqlite;
use mai_db::DbPool;
use rusqlite::{params, OptionalExtension};
use tokio::sync::broadcast;

use crate::error::RuntimeError;
use crate::fs_anchored::{compute_sha256_file, open_regular_in_roots, AuthorizedRoots};
use crate::lock::OperationLock;
use crate::lookup::{search_catalogs, takes_full_metadata, SearchGate, SearchQuery};

/// O mesmo teto da busca automática (`mai-app`, enrich).
const MAX_DESCRIPTION_CHARS: usize = 8000;

#[derive(Debug, Clone)]
pub struct IngestOutcome {
    pub file_id: i64,
    pub edition_id: i64,
    pub deduplicated: bool,
    pub auto_accepted: bool,
    pub top_score: f64,
}

/// S-E: the enumeration is anchored: the root is opened WITHOUT following symlinks anywhere in
/// its chain, every subdirectory is entered through the parent descriptor (`O_NOFOLLOW`), and the
/// entries are read from the descriptors (never from names that could be swapped meanwhile).
/// Symlinks and special files are skipped; the files are later re-opened anchored by `ingest`.
pub fn scan_directory_in_roots(
    roots: &AuthorizedRoots,
    dir: &Path,
) -> Result<Vec<PathBuf>, RuntimeError> {
    roots.validate_source_path(dir)?;
    let root_fd = crate::fs_anchored::open_dir_nofollow_chain(dir)?;
    let mut out = Vec::new();
    collect_files_recursive(roots, &root_fd, dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_files_recursive(
    roots: &AuthorizedRoots,
    dir_fd: &std::os::fd::OwnedFd,
    dir: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), RuntimeError> {
    use std::os::fd::AsRawFd;
    for (name, is_dir, is_regular) in crate::fs_anchored::list_dir_fd(dir_fd.as_raw_fd())? {
        let p = dir.join(&name);
        if is_dir {
            if let Ok(sub) = crate::fs_anchored::open_subdir_nofollow(dir_fd.as_raw_fd(), &name) {
                collect_files_recursive(roots, &sub, &p, out)?;
            }
        } else if is_regular
            && crate::watcher::is_supported_ebook_path(&p)
            && roots.validate_source_path(&p).is_ok()
        {
            out.push(p);
        }
    }
    Ok(())
}

/// S-E: runs `f` with a path whose resolution is the ALREADY VALIDATED inode (the descriptor that
/// was hashed): `<tmp>/mai-pin-<uuid>/<same file name>` -> `/proc/self/fd/<n>`. The extractor (and the
/// helper processes it spawns) therefore read the same source that was hashed, whatever happens to
/// the name meanwhile. N16.5: `/proc/self` (not `/proc/<pid>`) because the process is
/// non-dumpable (N16.4) and another process cannot open its `/proc/<pid>/fd`; a helper resolves
/// `/proc/self` as itself, so the extractor gets the descriptor TYPED (`extract_pinned`) and
/// hands it to the helper under the same number (C4; not handed over => the extraction fails
/// with `E_SOURCE_PIN_UNAVAILABLE`; the helper never reads by name). FAILS CLOSED: if the
/// alias cannot be built (no `/proc`, temp dir missing or read-only, ...) the source cannot be
/// pinned and the ingestion of this file is refused with `SourcePinUnavailable` (nothing is extracted from the name, nothing is persisted).
fn with_pinned_source<T>(
    file: &std::fs::File,
    path: &Path,
    f: impl FnOnce(&str) -> T,
) -> Result<T, RuntimeError> {
    use std::os::fd::AsRawFd;
    let alias = (|| -> Option<(PathBuf, PathBuf)> {
        let target = format!("/proc/self/fd/{}", file.as_raw_fd());
        if !Path::new(&target).exists() {
            return None;
        }
        let dir = std::env::temp_dir().join(format!("mai-pin-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).ok()?;
        let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        // Same file name as the real one: extractors derive fallbacks (title) from the stem.
        let name = path.file_name()?.to_str()?.to_string();
        let link = dir.join(name);
        std::os::unix::fs::symlink(&target, &link).ok()?;
        Some((dir, link))
    })();
    let Some((dir, link)) = alias else {
        return Err(RuntimeError::SourcePinUnavailable);
    };
    let r = link.to_str().map(f);
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_dir(&dir);
    r.ok_or(RuntimeError::SourcePinUnavailable)
}

fn stem_hint(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem.len() > 33
        && stem.as_bytes()[32] == b'_'
        && stem[..32].chars().all(|c| c.is_ascii_hexdigit())
    {
        return stem[33..].to_string();
    }
    stem.to_string()
}

fn clean_tag_strings(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in values {
        let val: String = item.split_whitespace().collect::<Vec<_>>().join(" ");
        if val.is_empty() {
            continue;
        }
        if seen.insert(val.to_lowercase()) {
            out.push(val);
        }
    }
    out
}

pub fn normalize_categories(categories: &[String]) -> Vec<String> {
    let mut parts = Vec::new();
    for raw in categories {
        if raw.trim().is_empty() {
            continue;
        }
        for seg in raw.split(['/', '>']) {
            let trimmed = seg.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    clean_tag_strings(&parts)
}

/// M10: os metadados de um arquivo do acervo, lidos pelo descritor já validado, sem gravar nada.
pub fn extract_in_roots(
    roots: &[PathBuf],
    path: &Path,
    extractor: &dyn FileExtractor,
) -> Result<Result<ExtractedMetadata, PortError>, RuntimeError> {
    let (file, _) = open_regular_in_roots(roots, path)?;
    with_pinned_source(&file, path, |p| extractor.extract_pinned(p, std::os::fd::AsFd::as_fd(&file)))
}

pub fn ingest_file_blocking(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    op_lock: &OperationLock,
    extractor: &dyn FileExtractor,
    providers: &[&dyn MetadataProvider],
    path: &Path,
    status_tx: Option<&broadcast::Sender<RuntimeStatusSnapshot>>,
) -> Result<IngestOutcome, RuntimeError> {
    ingest(pool, roots, op_lock, extractor, providers, path, status_tx, None)
}

/// Importação pela interface (M9): busca na ordem de `search_catalogs` e marca "sem resultado"
/// só quando a busca foi completa. O `mai-api` segue em `ingest_file_blocking`.
pub fn ingest_file_searching_blocking(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    op_lock: &OperationLock,
    extractor: &dyn FileExtractor,
    providers: &[&dyn MetadataProvider],
    path: &Path,
    gate: &dyn SearchGate,
) -> Result<IngestOutcome, RuntimeError> {
    ingest(pool, roots, op_lock, extractor, providers, path, None, Some(gate))
}

#[allow(clippy::too_many_arguments)]
fn ingest(
    pool: &DbPool,
    roots: &AuthorizedRoots,
    op_lock: &OperationLock,
    extractor: &dyn FileExtractor,
    providers: &[&dyn MetadataProvider],
    path: &Path,
    status_tx: Option<&broadcast::Sender<RuntimeStatusSnapshot>>,
    gate: Option<&dyn SearchGate>,
) -> Result<IngestOutcome, RuntimeError> {
    let _guard = op_lock.acquire_blocking();

    // Validate path inside authorized source roots and open anchored regular file fd
    let (mut file, ident) = open_regular_in_roots(&roots.source_roots, path)?;
    let sha256 = compute_sha256_file(&mut file)?;
    let path_str = path.to_str().ok_or(RuntimeError::PathTraversalOrSymlink)?;

    // Check deduplication by sha256
    let existing: Option<(i64, Option<i64>, String)> = pool.read(|conn| {
        conn.query_row(
            "SELECT id, edition_id, path FROM file WHERE sha256 = ?1 LIMIT 1",
            params![&sha256],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))
    })?;

    // Um arquivo desvinculado conserva o hash. Não o envie aos catálogos durante uma nova varredura.
    if matches!(existing, Some((_, None, _))) {
        return Err(RuntimeError::AlreadyExists);
    }
    if let Some((fid, Some(eid), existing_path)) = existing {
        let all_roots: Vec<PathBuf> = roots
            .source_roots
            .iter()
            .chain(&roots.organizer_roots)
            .cloned()
            .collect();
        let retained_path = match open_regular_in_roots(&all_roots, Path::new(&existing_path)) {
            Ok(_) => existing_path.as_str(),
            Err(RuntimeError::NotFound) => {
                if mai_db::organize::SqliteOrganizeStore::new(pool).touches_original(&existing_path, &existing_path)? {
                    return Err(RuntimeError::NotFound);
                }
                path_str
            },
            Err(error) => return Err(error),
        };
        let now = now_utc_sqlite();
        pool.write_immediate(|conn| {
            conn.execute(
                "UPDATE file SET path = ?1, last_seen = ?2 WHERE id = ?3",
                params![retained_path, &now, fid],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        })?;
        return Ok(IngestOutcome {
            file_id: fid,
            edition_id: eid,
            deduplicated: true,
            auto_accepted: true,
            top_score: 1.0,
        });
    }

    let hint = stem_hint(path);
    // S-E: extraction reads the SAME validated inode that was hashed (not a re-opened name).
    let (extracted, guessed_type) = with_pinned_source(&file, path, |p| {
        extractor.extract_pinned_with_type(p, std::os::fd::AsFd::as_fd(&file))
    })??;
    let mut identifiers = extracted.identifiers.clone();
    if !hint.is_empty() {
        identifiers.push(hint.clone());
    }
    let local = LocalMetadata {
        title: extracted
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                if hint.is_empty() {
                    None
                } else {
                    Some(hint.clone())
                }
            }),
        authors: extracted.authors.clone(),
        identifiers,
        language: extracted.language.clone(),
        year: extracted.year,
        pages: extracted.pages,
    };

    let planned = gate.map(|gate| {
        let query = SearchQuery {
            local: &local,
            provisional_title: local.title.as_deref().is_none_or(|t| is_provisional_title(t, Some(&hint))),
            send_title: true,
            is_pdf: path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")),
        };
        search_catalogs(providers, &query, gate)
    });
    let mut scored: Vec<ScoredCandidate> = Vec::new();
    for provider in providers.iter().filter(|p| planned.is_none() && takes_full_metadata(**p)) {
        match provider.search(&local) {
            Ok(cands) => {
                for cand in cands {
                    let (score, title_sim, author_sim) = score_candidate(&local, &cand);
                    scored.push(ScoredCandidate {
                        stage: "search".to_string(),
                        candidate: cand,
                        score,
                        title_sim,
                        author_sim,
                    });
                }
            }
            Err(_) => {
                // Partial provider failure is non-fatal (REQ8)
                continue;
            }
        }
    }

    // S-E: the name still designates the inode that was hashed and extracted; otherwise nothing
    // is persisted for it.
    let (_again, ident_now) = open_regular_in_roots(&roots.source_roots, path)?;
    if ident_now.dev != ident.dev || ident_now.ino != ident.ino {
        return Err(RuntimeError::UnexpectedConcurrentInodeChange);
    }

    let complete = planned.as_ref().is_some_and(|found| found.complete);
    let outcome = planned.map_or_else(|| reconcile(scored), |found| found.outcome);
    let chosen = outcome.chosen.as_ref();
    let auto_accepted = chosen.is_some();

    let (file_id, edition_id) = persist_ingested_book(
        pool,
        path,
        &sha256,
        ident.size as i64,
        extracted.drm,
        &local,
        chosen,
        &outcome.ranked,
        outcome.top_score,
        complete && outcome.top_score < REVIEW_MIN_SCORE,
        // LA-3: o palpite vale só sem candidato de catálogo aceito.
        guessed_type.filter(|_| chosen.is_none()),
    )?;

    if let Some(stx) = status_tx {
        let _ = stx.send(RuntimeStatusSnapshot {
            watcher: "running".to_string(),
            queue: 0,
            running: 0,
            last_ingest: Some(mai_db::time::now_utc_iso()),
            event: Some("ingest_completed".to_string()),
        });
    }

    Ok(IngestOutcome {
        file_id,
        edition_id,
        deduplicated: false,
        auto_accepted,
        top_score: outcome.top_score,
    })
}

#[allow(clippy::too_many_arguments)]
fn persist_ingested_book(
    pool: &DbPool,
    path: &Path,
    sha256: &str,
    size_bytes: i64,
    drm: bool,
    local: &LocalMetadata,
    chosen: Option<&Candidate>,
    ranked: &[ScoredCandidate],
    top_score: f64,
    no_result: bool,
    item_type: Option<&str>,
) -> Result<(i64, i64), RuntimeError> {
    let now = now_utc_sqlite();
    let path_str = path.to_str().ok_or(RuntimeError::PathTraversalOrSymlink)?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    let fmt = ext.as_deref().map(|s| s.to_uppercase());

    let title = chosen
        .and_then(|c| c.title.clone())
        .or_else(|| local.title.clone())
        .or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "Sem titulo".to_string());
    let sort_title = normalize(&title);
    let language = chosen
        .and_then(|c| c.language.clone())
        .or_else(|| local.language.clone());
    let pages = chosen.and_then(|c| c.pages).or(local.pages);
    // A sinopse do catálogo vai para a obra, limpa como na busca automática; a que já existe fica.
    let description = chosen
        .and_then(mai_providers::candidate_description)
        .map(|text| clean_remote(&text, MAX_DESCRIPTION_CHARS, true))
        .filter(|text| !text.is_empty());

    let authors = if let Some(c) = chosen.filter(|c| !c.authors.is_empty()) {
        c.authors.clone()
    } else if !local.authors.is_empty() {
        local.authors.clone()
    } else {
        vec!["Desconhecido".to_string()]
    };

    let res = pool.write_immediate(|conn| {
        let work_id: i64 = match conn
            .query_row(
                "SELECT id FROM work WHERE sort_title = ?1 LIMIT 1",
                params![&sort_title],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))?
        {
            Some(wid) => wid,
            None => {
                conn.execute(
                    "INSERT INTO work(title, sort_title, language, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![&title, &sort_title, language.as_deref(), &now],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
                conn.last_insert_rowid()
            }
        };
        if let Some(description) = &description {
            conn.execute(
                "UPDATE work SET description = COALESCE(NULLIF(description, ''), ?1) WHERE id = ?2",
                params![description, work_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        }

        for author_name in &authors {
            let aid: i64 = match conn
                .query_row(
                    "SELECT id FROM author WHERE name = ?1 LIMIT 1",
                    params![author_name],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| PortError::Storage(e.to_string()))?
            {
                Some(id) => id,
                None => {
                    conn.execute("INSERT INTO author(name) VALUES (?1)", params![author_name])
                        .map_err(|e| PortError::Storage(e.to_string()))?;
                    conn.last_insert_rowid()
                }
            };
            conn.execute(
                "INSERT OR IGNORE INTO work_author(work_id, author_id, role) VALUES (?1, ?2, 'author')",
                params![work_id, aid],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;

            if let Some(c) = chosen {
                if let Some(auth_ids) = c.author_ids.get(author_name) {
                    for (scheme, val) in auth_ids {
                        let sc = scheme.trim().to_uppercase();
                        let vc = val.trim();
                        if !sc.is_empty() && !vc.is_empty() {
                            conn.execute(
                                "INSERT OR IGNORE INTO author_identifier(author_id, scheme, value) VALUES (?1, ?2, ?3)",
                                params![aid, sc, vc],
                            )
                            .map_err(|e| PortError::Storage(e.to_string()))?;
                        }
                    }
                }
            }
        }

        let publisher = chosen.and_then(|c| c.publisher.as_deref());
        let pub_year = chosen.and_then(|c| c.year).or(local.year);
        let cover_url = chosen.and_then(|c| c.cover_url.as_deref());

        conn.execute(
            "INSERT INTO edition(work_id, title, publisher, pub_year, pages, format, language, cover_url, read_status, created_at,
                                 item_type)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'unread', ?9, COALESCE(?10, 'book'))",
            params![
                work_id,
                &title,
                publisher,
                pub_year,
                pages,
                fmt.as_deref(),
                language.as_deref(),
                cover_url,
                &now,
                item_type
            ],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
        let edition_id = conn.last_insert_rowid();

        conn.execute(
            "INSERT INTO file(edition_id, path, ext, size_bytes, sha256, drm, added_at, last_seen)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                edition_id,
                path_str,
                ext.as_deref(),
                size_bytes,
                sha256,
                if drm { 1 } else { 0 },
                &now
            ],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
        let file_id = conn.last_insert_rowid();

        if let Some(c) = chosen {
            for (scheme, value) in &c.ids {
                if !value.trim().is_empty() {
                    conn.execute(
                        "INSERT OR IGNORE INTO identifier(edition_id, scheme, value) VALUES (?1, ?2, ?3)",
                        params![edition_id, scheme, value.trim()],
                    )
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                }
            }

            let cats = normalize_categories(&c.categories);
            for tag_name in cats {
                let tid: i64 = match conn
                    .query_row(
                        "SELECT id FROM tag WHERE name = ?1 LIMIT 1",
                        params![&tag_name],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| PortError::Storage(e.to_string()))?
                {
                    Some(id) => id,
                    None => {
                        conn.execute("INSERT INTO tag(name) VALUES (?1)", params![&tag_name])
                            .map_err(|e| PortError::Storage(e.to_string()))?;
                        conn.last_insert_rowid()
                    }
                };
                conn.execute(
                    "INSERT OR IGNORE INTO book_tag(edition_id, tag_id) VALUES (?1, ?2)",
                    params![edition_id, tid],
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            }
        }

        let candidates_json = mai_core::domain::candidates_to_json(ranked);
        let chosen_provider = chosen
            .map(|c| c.source.as_str())
            .or_else(|| no_result.then_some(mai_db::identify::NO_RESULT));
        conn.execute(
            "INSERT INTO identify_result(edition_id, auto_accepted, chosen_provider, top_score, candidates_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                edition_id,
                if chosen.is_some() { 1 } else { 0 },
                chosen_provider,
                top_score,
                &candidates_json,
                &now
            ],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

        for (rank, sc) in ranked.iter().enumerate() {
            let is_accepted = chosen.is_some_and(|c| c.source == sc.candidate.source && rank == 0);
            conn.execute(
                "INSERT INTO match_event(edition_id, stage, provider, candidate_rank, score, accepted, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    edition_id,
                    &sc.stage,
                    &sc.candidate.source,
                    rank as i64,
                    sc.score,
                    if is_accepted { 1 } else { 0 },
                    &now
                ],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        }

        FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
        Ok((file_id, edition_id))
    })?;

    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mai_core::domain::ExtractedMetadata;
    use mai_core::plugin::{MetadataPolicy, TitleUse};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    struct Extractor;
    impl FileExtractor for Extractor {
        fn extract(&self, _path: &str) -> Result<ExtractedMetadata, PortError> {
            Ok(ExtractedMetadata {
                title: Some("Um livro".into()),
                authors: vec!["Ana".into(), "Bia".into()],
                identifiers: vec!["9780131103627".into()],
                language: Some("pt".into()),
                year: Some(2001),
                pages: Some(100),
                format: Some("epub".into()),
                drm: false,
            })
        }
    }

    struct Recorder {
        name: &'static str,
        policy: Option<MetadataPolicy>,
        calls: Mutex<usize>,
    }
    impl MetadataProvider for Recorder {
        fn name(&self) -> &'static str {
            self.name
        }
        fn search(&self, _local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
            *self.calls.lock().unwrap() += 1;
            Ok(Vec::new())
        }
        fn policy(&self) -> Option<&MetadataPolicy> {
            self.policy.as_ref()
        }
    }

    /// PLG-8: sem `SearchGate`, a ingestão manda a ficha inteira; um plugin fica de fora desse caminho.
    #[test]
    fn plg8_ingest_without_a_gate_never_asks_a_plugin() {
        let tmp = tempfile::TempDir::new().unwrap();
        let inbox = tmp.path().join("inbox");
        let library = tmp.path().join("library");
        for dir in [tmp.path(), inbox.as_path(), library.as_path()] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let request = crate::catalog::OpenRequest {
            db_path: tmp.path().join("t.db"),
            create: true,
            readers: 1,
            ..Default::default()
        };
        let pool = crate::catalog::open(&request).unwrap().pool;
        let roots = AuthorizedRoots::new(vec![inbox.clone()], vec![library]);
        let book = inbox.join("livro.epub");
        std::fs::write(&book, b"conteudo").unwrap();
        let legacy = Recorder { name: "legacy", policy: None, calls: Mutex::new(0) };
        let policy = MetadataPolicy { identifiers: &[], by_title: TitleUse::Always, auto_apply: true };
        let plugin = Recorder { name: "plugin", policy: Some(policy), calls: Mutex::new(0) };
        ingest_file_blocking(&pool, &roots, &OperationLock::new(), &Extractor, &[&legacy, &plugin], &book, None).unwrap();
        assert_eq!((*legacy.calls.lock().unwrap(), *plugin.calls.lock().unwrap()), (1, 0));
    }
    /// Extrator com o palpite de tipo de LA-3.
    struct Typed(Option<&'static str>);
    impl FileExtractor for Typed {
        fn extract(&self, path: &str) -> Result<ExtractedMetadata, PortError> {
            Extractor.extract(path)
        }
        fn extract_pinned_with_type(
            &self,
            path: &str,
            _source: std::os::fd::BorrowedFd<'_>,
        ) -> Result<(ExtractedMetadata, Option<&'static str>), PortError> {
            self.extract(path).map(|meta| (meta, self.0))
        }
    }

    /// LA-3: sem candidato de catálogo, a edição nasce com o tipo do palpite; sem palpite, `book`.
    #[test]
    fn la3_ingest_records_the_guessed_type() {
        let tmp = tempfile::TempDir::new().unwrap();
        let inbox = tmp.path().join("inbox");
        let library = tmp.path().join("library");
        for dir in [tmp.path(), inbox.as_path(), library.as_path()] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let request = crate::catalog::OpenRequest {
            db_path: tmp.path().join("t.db"),
            create: true,
            readers: 1,
            ..Default::default()
        };
        let pool = crate::catalog::open(&request).unwrap().pool;
        let roots = AuthorizedRoots::new(vec![inbox.clone()], vec![library]);
        let lock = OperationLock::new();
        let mut kinds = Vec::new();
        for (name, guess) in [("artigo.pdf", Some("article")), ("livro.pdf", None)] {
            let file = inbox.join(name);
            std::fs::write(&file, name.as_bytes()).unwrap();
            let outcome = ingest_file_blocking(&pool, &roots, &lock, &Typed(guess), &[], &file, None).unwrap();
            let kind: String = pool
                .read(|conn| {
                    conn.query_row("SELECT item_type FROM edition WHERE id = ?1", [outcome.edition_id], |r| r.get(0))
                        .map_err(|e| PortError::Storage(e.to_string()))
                })
                .unwrap();
            kinds.push(kind);
        }
        assert_eq!(kinds, ["article", "book"]);
    }
}
