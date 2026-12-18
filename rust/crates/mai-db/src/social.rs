use std::collections::HashMap;

use mai_core::ports::PortError;
use mai_core::reading::ReadingStatus;
use mai_core::social::{
    build_tags, dedupe_authors, desired_read_status, merge_tags, GoodreadsRow, GoodreadsSyncOptions,
    GoodreadsSyncResult,
};
use mai_core::text::normalize;
use rusqlite::{params, Connection, OptionalExtension};

use crate::books::{set_edition_tags_tx, set_work_authors_tx};
use crate::fts::FtsIndexer;
use crate::time::now_utc_sqlite;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchKind {
    Goodreads,
    Isbn,
    Title,
}

mod desktop;
pub use desktop::{goodreads_candidates, insert_goodreads_tx};

pub fn sync_goodreads_conn(
    conn: &Connection,
    rows: &[GoodreadsRow],
    opts: &GoodreadsSyncOptions,
) -> Result<GoodreadsSyncResult, PortError> {
    let mut result = GoodreadsSyncResult {
        dry_run: opts.dry_run,
        ..Default::default()
    };

    let mut isbn_cache: HashMap<String, Option<i64>> = HashMap::new();
    let mut goodreads_cache: HashMap<String, Option<i64>> = HashMap::new();
    let mut title_cache: HashMap<(String, String), Option<i64>> = HashMap::new();

    for row in rows {
        result.total += 1;
        if row.title.is_empty() && row.isbn13.is_none() && row.goodreads_id.is_none() {
            result.skipped_no_title += 1;
            continue;
        }

        if let Some((edition_id, match_kind)) = find_matching_edition(
            conn,
            row,
            &mut isbn_cache,
            &mut goodreads_cache,
            &mut title_cache,
        )? {
            result.matched += 1;
            match match_kind {
                MatchKind::Goodreads => result.matched_goodreads_id += 1,
                MatchKind::Isbn => result.matched_isbn += 1,
                MatchKind::Title => result.matched_title += 1,
            }

            let changed = apply_updates(conn, edition_id, row, opts, &mut result)?;
            if changed {
                result.updated += 1;
                if !opts.dry_run {
                    let now = now_utc_sqlite();
                    conn.execute(
                        "UPDATE edition SET updated_at = ?1 WHERE id = ?2",
                        params![&now, edition_id],
                    )
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                    FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
                }
            } else {
                result.unchanged += 1;
            }
            continue;
        }

        if !opts.create_missing {
            result.skipped_missing += 1;
            continue;
        }

        result.created += 1;
        if opts.dry_run {
            continue;
        }

        let edition_id = create_edition_from_row(conn, row, opts, &mut result)?;
        FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
    }

    Ok(result)
}

fn find_matching_edition(
    conn: &Connection,
    row: &GoodreadsRow,
    isbn_cache: &mut HashMap<String, Option<i64>>,
    goodreads_cache: &mut HashMap<String, Option<i64>>,
    title_cache: &mut HashMap<(String, String), Option<i64>>,
) -> Result<Option<(i64, MatchKind)>, PortError> {
    if let Some(ref gid) = row.goodreads_id {
        if let Some(cached) = goodreads_cache.get(gid) {
            if let Some(eid) = cached {
                return Ok(Some((*eid, MatchKind::Goodreads)));
            }
        } else {
            let found = find_by_identifier(conn, "GOODREADS", gid)?;
            goodreads_cache.insert(gid.clone(), found);
            if let Some(eid) = found {
                return Ok(Some((eid, MatchKind::Goodreads)));
            }
        }
    }

    if let Some(ref isbn) = row.isbn13 {
        if let Some(cached) = isbn_cache.get(isbn) {
            if let Some(eid) = cached {
                return Ok(Some((*eid, MatchKind::Isbn)));
            }
        } else {
            let found = find_by_isbn(conn, isbn)?;
            isbn_cache.insert(isbn.clone(), found);
            if let Some(eid) = found {
                return Ok(Some((eid, MatchKind::Isbn)));
            }
        }
    }

    if !row.title.is_empty() {
        let primary_author = row
            .authors
            .iter()
            .find(|a| !a.is_empty())
            .map(|a| a.to_lowercase())
            .unwrap_or_default();
        let key = (normalize(&row.title), primary_author);
        if let Some(cached) = title_cache.get(&key) {
            if let Some(eid) = cached {
                return Ok(Some((*eid, MatchKind::Title)));
            }
        } else {
            let found = find_by_title_author(conn, &row.title, &row.authors)?;
            title_cache.insert(key, found);
            if let Some(eid) = found {
                return Ok(Some((eid, MatchKind::Title)));
            }
        }
    }

    Ok(None)
}

fn find_by_identifier(
    conn: &Connection,
    scheme: &str,
    value: &str,
) -> Result<Option<i64>, PortError> {
    conn.query_row(
        "SELECT edition_id FROM identifier WHERE scheme = ?1 AND value = ?2 LIMIT 1",
        params![scheme, value],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| PortError::Storage(e.to_string()))
}

fn find_by_isbn(conn: &Connection, value: &str) -> Result<Option<i64>, PortError> {
    conn.query_row(
        "SELECT edition_id FROM identifier
         WHERE value = ?1 AND scheme IN ('ISBN13', 'ISBN10', 'ISBN')
         LIMIT 1",
        params![value],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| PortError::Storage(e.to_string()))
}

fn find_by_title_author(
    conn: &Connection,
    title: &str,
    authors: &[String],
) -> Result<Option<i64>, PortError> {
    let sort_title = normalize(title);
    if sort_title.is_empty() {
        return Ok(None);
    }

    for author in dedupe_authors(authors) {
        let work_id: Option<i64> = conn
            .query_row(
                "SELECT w.id
                 FROM work w
                 JOIN work_author wa ON wa.work_id = w.id
                 JOIN author a ON a.id = wa.author_id
                 WHERE w.sort_title = ?1 AND LOWER(a.name) = ?2
                 LIMIT 1",
                params![&sort_title, author.to_lowercase()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        if let Some(wid) = work_id {
            return pick_edition_for_work(conn, wid, title);
        }
    }

    let mut stmt = conn
        .prepare("SELECT id FROM work WHERE sort_title = ?1 LIMIT 2")
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let works = stmt
        .query_map(params![&sort_title], |r| r.get::<_, i64>(0))
        .map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    if works.len() == 1 {
        return pick_edition_for_work(conn, works[0], title);
    }
    Ok(None)
}

fn pick_edition_for_work(
    conn: &Connection,
    work_id: i64,
    title: &str,
) -> Result<Option<i64>, PortError> {
    let mut stmt = conn
        .prepare("SELECT id, title FROM edition WHERE work_id = ?1 ORDER BY id ASC")
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let editions = stmt
        .query_map(params![work_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    if editions.is_empty() {
        return Ok(None);
    }
    let norm_title = normalize(title);
    for (eid, etitle) in &editions {
        if normalize(etitle.as_deref().unwrap_or("")) == norm_title {
            return Ok(Some(*eid));
        }
    }
    Ok(Some(editions[0].0))
}

fn apply_updates(
    conn: &Connection,
    edition_id: i64,
    row: &GoodreadsRow,
    opts: &GoodreadsSyncOptions,
    result: &mut GoodreadsSyncResult,
) -> Result<bool, PortError> {
    let mut updated = false;

    let (current_status, current_rating): (String, Option<f64>) = conn
        .query_row(
            "SELECT COALESCE(read_status, 'unread'), rating FROM edition WHERE id = ?1",
            params![edition_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    if opts.apply_read_status {
        if let Some(desired) = desired_read_status(row.exclusive_shelf.as_deref()) {
            if desired == "read" {
                if current_status != "read" {
                    updated = true;
                    result.read_status_updates += 1;
                    if !opts.dry_run {
                        crate::reading::set_catalog_status_tx(conn, edition_id, ReadingStatus::Read)?;
                    }
                }
            } else if (opts.force_read_status || current_status != "read")
                && current_status != "unread"
            {
                updated = true;
                result.read_status_updates += 1;
                if !opts.dry_run {
                    crate::reading::set_catalog_status_tx(conn, edition_id, ReadingStatus::WantToRead)?;
                }
            }
        }
    }

    if opts.apply_rating {
        if let Some(new_rating) = row.rating {
            if (opts.overwrite_rating || current_rating.is_none())
                && current_rating != Some(new_rating)
            {
                updated = true;
                result.rating_updates += 1;
                if !opts.dry_run {
                    conn.execute(
                        "UPDATE edition SET rating = ?1 WHERE id = ?2",
                        params![new_rating, edition_id],
                    )
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                    crate::reading::save_latest_rating(conn, edition_id, Some(new_rating))?;
                }
            }
        }
    }

    if opts.apply_tags {
        let new_tags = build_tags(row, opts);
        if !new_tags.is_empty() {
            let mut stmt = conn
                .prepare(
                    "SELECT t.name FROM book_tag bt JOIN tag t ON t.id = bt.tag_id WHERE bt.edition_id = ?1 ORDER BY t.name ASC",
                )
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let existing = stmt
                .query_map(params![edition_id], |r| r.get::<_, String>(0))
                .map_err(|e| PortError::Storage(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let merged = merge_tags(&existing, &new_tags);
            if merged != existing {
                updated = true;
                result.tag_updates += 1;
                if !opts.dry_run {
                    set_edition_tags_tx(conn, edition_id, &merged)?;
                }
            }
        }
    }

    if opts.apply_identifiers {
        let mut identifiers_added = false;
        if let Some(ref gid) = row.goodreads_id {
            identifiers_added |=
                ensure_identifier(conn, edition_id, "GOODREADS", gid, result, !opts.dry_run)?;
        }
        if let Some(ref isbn) = row.isbn13 {
            identifiers_added |=
                ensure_identifier(conn, edition_id, "ISBN13", isbn, result, !opts.dry_run)?;
        }
        if identifiers_added {
            updated = true;
            result.identifier_updates += 1;
        }
    }

    Ok(updated)
}

fn create_edition_from_row(
    conn: &Connection,
    row: &GoodreadsRow,
    opts: &GoodreadsSyncOptions,
    result: &mut GoodreadsSyncResult,
) -> Result<i64, PortError> {
    let title = if row.title.is_empty() {
        "Sem titulo"
    } else {
        row.title.as_str()
    };
    let now = now_utc_sqlite();

    conn.execute(
        "INSERT INTO work(title, sort_title, created_at) VALUES (?1, ?2, ?3)",
        params![title, normalize(title), &now],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;
    let work_id = conn.last_insert_rowid();

    let authors = if row.authors.is_empty() {
        vec!["Desconhecido".to_string()]
    } else {
        dedupe_authors(&row.authors)
    };
    set_work_authors_tx(conn, work_id, &authors)?;

    let rating = if opts.apply_rating { row.rating } else { None };
    let read_status = if opts.apply_read_status {
        desired_read_status(row.exclusive_shelf.as_deref()).unwrap_or("unread")
    } else {
        "unread"
    };

    conn.execute(
        "INSERT INTO edition(work_id, title, publisher, pub_year, pages, rating, read_status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            work_id,
            title,
            row.publisher,
            row.pub_year,
            row.pages,
            rating,
            read_status,
            &now
        ],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;
    let edition_id = conn.last_insert_rowid();
    if let Some(value) = rating {
        crate::reading::apply_legacy_read_status_tx(conn, edition_id, read_status)?;
        crate::reading::save_latest_rating(conn, edition_id, Some(value))?;
    }

    if opts.apply_identifiers {
        if let Some(ref gid) = row.goodreads_id {
            ensure_identifier(conn, edition_id, "GOODREADS", gid, result, true)?;
        }
        if let Some(ref isbn) = row.isbn13 {
            ensure_identifier(conn, edition_id, "ISBN13", isbn, result, true)?;
        }
    }

    if opts.apply_tags {
        let tags = build_tags(row, opts);
        if !tags.is_empty() {
            set_edition_tags_tx(conn, edition_id, &tags)?;
        }
    }

    Ok(edition_id)
}

fn ensure_identifier(
    conn: &Connection,
    edition_id: i64,
    scheme: &str,
    value: &str,
    result: &mut GoodreadsSyncResult,
    apply: bool,
) -> Result<bool, PortError> {
    let cleaned = value.trim();
    if cleaned.is_empty() {
        return Ok(false);
    }
    let existing: Option<i64> = conn
        .query_row(
            "SELECT edition_id FROM identifier WHERE scheme = ?1 AND value = ?2 LIMIT 1",
            params![scheme, cleaned],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    if let Some(other_eid) = existing {
        if other_eid != edition_id {
            result.warnings.push(format!(
                "Identificador {scheme}={cleaned} ja pertence a edicao {other_eid}"
            ));
        }
        return Ok(false);
    }

    if apply {
        conn.execute(
            "INSERT INTO identifier(edition_id, scheme, value) VALUES (?1, ?2, ?3)",
            params![edition_id, scheme, cleaned],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    Ok(true)
}
