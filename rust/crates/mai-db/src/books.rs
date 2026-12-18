use std::collections::{BTreeSet, HashMap};

use mai_core::domain::{
    BookFilter, BookPatch, BookRow, BulkUpdate, EditionDetail, ExternalRatingRow, FileRow,
    HistoryRow, IdentifierRow, ProviderRow, ReviewItem,
};
use mai_core::ports::PortError;
use mai_core::text::normalize;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use crate::fts::FtsIndexer;
use crate::identify::{back_to_pending_tx, search_key_conn};
use crate::time::{normalize_timestamp_opt, now_utc_sqlite};

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn cover_url_from_identifiers(idents: &[IdentifierRow]) -> Option<String> {
    let isbn = idents
        .iter()
        .find(|i| i.scheme.eq_ignore_ascii_case("ISBN13"))
        .or_else(|| idents.iter().find(|i| i.scheme.eq_ignore_ascii_case("ISBN10")))
        .map(|i| i.value.as_str())?;
    let cleaned: String = isbn
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x')
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(format!("https://covers.openlibrary.org/b/isbn/{cleaned}-M.jpg"))
    }
}

pub fn list_books_conn(
    conn: &Connection,
    filter: &BookFilter,
) -> Result<(i64, Vec<BookRow>), PortError> {
    let mut joins = String::from("FROM active_edition e JOIN work w ON w.id = e.work_id");
    let mut wheres: Vec<String> = Vec::new();
    let mut bind_vals: Vec<SqlValue> = Vec::new();

    if let Some(rs) = filter.read_status.as_deref().filter(|s| !s.is_empty()) {
        wheres.push("e.read_status = ?".to_string());
        bind_vals.push(SqlValue::Text(rs.to_string()));
    }

    if let Some(fmt) = filter.format.as_deref().filter(|s| !s.is_empty()) {
        wheres.push("LOWER(e.format) = LOWER(?)".to_string());
        bind_vals.push(SqlValue::Text(fmt.trim().to_string()));
    }

    if let Some(cid) = filter.collection_id {
        joins.push_str(" JOIN collection_item ci ON ci.edition_id = e.id");
        wheres.push("ci.collection_id = ?".to_string());
        bind_vals.push(SqlValue::Integer(cid));
    } else if filter.unfiled_only {
        joins.push_str(" LEFT JOIN collection_item ci ON ci.edition_id = e.id");
        wheres.push("ci.edition_id IS NULL".to_string());
    }

    if let Some(q) = filter.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        joins.push_str(" JOIN search ON search.rowid = e.id");
        wheres.push("search MATCH ?".to_string());
        bind_vals.push(SqlValue::Text(q.to_string()));
    }

    if let Some(author) = filter.author.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        joins.push_str(
            " JOIN work_author wa_f ON wa_f.work_id = w.id JOIN author a_f ON a_f.id = wa_f.author_id",
        );
        wheres.push("LOWER(a_f.name) LIKE LOWER(?)".to_string());
        bind_vals.push(SqlValue::Text(format!("%{author}%")));
    }

    if let Some(tag) = filter.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        joins.push_str(" JOIN book_tag bt_f ON bt_f.edition_id = e.id JOIN tag t_f ON t_f.id = bt_f.tag_id");
        wheres.push("LOWER(t_f.name) LIKE LOWER(?)".to_string());
        bind_vals.push(SqlValue::Text(format!("%{tag}%")));
    }

    if let Some(lang) = filter.language.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        wheres.push("e.language = ?".to_string());
        bind_vals.push(SqlValue::Text(lang.to_string()));
    }

    if let Some(year) = filter.year {
        wheres.push("e.pub_year = ?".to_string());
        bind_vals.push(SqlValue::Integer(year as i64));
    }

    let where_clause = if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(DISTINCT e.id) {joins}{where_clause}");
    let total: i64 = conn
        .query_row(&count_sql, params_from_iter(bind_vals.iter()), |row| row.get(0))
        .map_err(|e| PortError::Storage(format!("list_books count failed: {e}")))?;

    let mut page_vals = bind_vals;
    page_vals.push(SqlValue::Integer(filter.limit as i64));
    page_vals.push(SqlValue::Integer(filter.offset as i64));

    let page_sql = format!(
        "SELECT DISTINCT e.id, e.work_id, COALESCE(NULLIF(e.title,''), w.title, '(sem título)'),
                e.pub_year, e.pages, e.language, e.format, e.created_at, e.cover_url,
                COALESCE(e.read_status, 'unread')
         {joins}{where_clause}
         ORDER BY e.created_at DESC, e.id DESC
         LIMIT ? OFFSET ?"
    );

    let mut stmt = conn
        .prepare(&page_sql)
        .map_err(|e| PortError::Storage(format!("list_books prepare failed: {e}")))?;

    struct RawEdition {
        id: i64,
        work_id: i64,
        title: String,
        year: Option<i32>,
        pages: Option<i32>,
        language: Option<String>,
        fmt: Option<String>,
        created_at: Option<String>,
        cover_url: Option<String>,
        read_status: String,
    }

    let editions = stmt
        .query_map(params_from_iter(page_vals.iter()), |row| {
            Ok(RawEdition {
                id: row.get(0)?,
                work_id: row.get(1)?,
                title: row.get(2)?,
                year: row.get(3)?,
                pages: row.get(4)?,
                language: row.get(5)?,
                fmt: row.get(6)?,
                created_at: row.get(7)?,
                cover_url: row.get(8)?,
                read_status: row.get(9)?,
            })
        })
        .map_err(|e| PortError::Storage(format!("list_books query failed: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(format!("list_books collect failed: {e}")))?;

    if editions.is_empty() {
        return Ok((total, Vec::new()));
    }

    let edition_ids: Vec<i64> = editions.iter().map(|e| e.id).collect();
    let work_ids: Vec<i64> = editions
        .iter()
        .map(|e| e.work_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let authors_by_work = batch_authors_by_work(conn, &work_ids)?;
    let series_by_work = batch_series_by_work(conn, &work_ids)?;
    let tags_by_edition = batch_tags_by_edition(conn, &edition_ids)?;
    let files_by_edition = batch_primary_file_by_edition(conn, &edition_ids)?;
    let idents_by_edition = batch_identifiers_by_edition(conn, &edition_ids)?;

    let rows = editions
        .into_iter()
        .map(|ed| {
            let authors = authors_by_work
                .get(&ed.work_id)
                .map(|v| v.join(", "))
                .unwrap_or_default();
            let series = series_by_work.get(&ed.work_id).map(|(s, _)| s.clone());
            let tags = tags_by_edition
                .get(&ed.id)
                .map(|v| v.join(", "))
                .unwrap_or_default();
            let file_path = files_by_edition.get(&ed.id).cloned();
            let cover_url = ed.cover_url.or_else(|| {
                idents_by_edition
                    .get(&ed.id)
                    .and_then(|ids| cover_url_from_identifiers(ids))
            });

            BookRow {
                edition_id: ed.id,
                work_id: ed.work_id,
                title: ed.title,
                authors,
                year: ed.year,
                pages: ed.pages,
                series,
                language: ed.language,
                tags,
                fmt: ed.fmt,
                added_at: normalize_timestamp_opt(ed.created_at),
                file_path,
                cover_url,
                read_status: ed.read_status,
            }
        })
        .collect();

    Ok((total, rows))
}

fn batch_authors_by_work(
    conn: &Connection,
    work_ids: &[i64],
) -> Result<HashMap<i64, Vec<String>>, PortError> {
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    if work_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT wa.work_id, a.name
         FROM work_author wa
         JOIN author a ON a.id = wa.author_id
         WHERE wa.work_id IN ({})
         ORDER BY a.id ASC",
        placeholders(work_ids.len())
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| PortError::Storage(format!("batch_authors prepare failed: {e}")))?;
    let rows = stmt
        .query_map(params_from_iter(work_ids.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| PortError::Storage(format!("batch_authors query failed: {e}")))?;
    for item in rows {
        let (wid, name) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        map.entry(wid).or_default().push(name);
    }
    Ok(map)
}

fn batch_series_by_work(
    conn: &Connection,
    work_ids: &[i64],
) -> Result<HashMap<i64, (String, Option<f64>)>, PortError> {
    let mut map: HashMap<i64, (String, Option<f64>)> = HashMap::new();
    if work_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT se.work_id, s.name, se.position
         FROM series_entry se
         JOIN series s ON s.id = se.series_id
         WHERE se.work_id IN ({})
         ORDER BY (se.position IS NULL) ASC, COALESCE(se.position, 0.0) ASC, s.name ASC",
        placeholders(work_ids.len())
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| PortError::Storage(format!("batch_series prepare failed: {e}")))?;
    let rows = stmt
        .query_map(params_from_iter(work_ids.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<f64>>(2)?,
            ))
        })
        .map_err(|e| PortError::Storage(format!("batch_series query failed: {e}")))?;
    for item in rows {
        let (wid, name, pos) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        map.entry(wid).or_insert((name, pos));
    }
    Ok(map)
}

fn batch_tags_by_edition(
    conn: &Connection,
    edition_ids: &[i64],
) -> Result<HashMap<i64, Vec<String>>, PortError> {
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    if edition_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT bt.edition_id, t.name
         FROM book_tag bt
         JOIN tag t ON t.id = bt.tag_id
         WHERE bt.edition_id IN ({})
         ORDER BY t.name ASC",
        placeholders(edition_ids.len())
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| PortError::Storage(format!("batch_tags prepare failed: {e}")))?;
    let rows = stmt
        .query_map(params_from_iter(edition_ids.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| PortError::Storage(format!("batch_tags query failed: {e}")))?;
    for item in rows {
        let (eid, name) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        map.entry(eid).or_default().push(name);
    }
    Ok(map)
}

fn batch_primary_file_by_edition(
    conn: &Connection,
    edition_ids: &[i64],
) -> Result<HashMap<i64, String>, PortError> {
    let mut map: HashMap<i64, String> = HashMap::new();
    if edition_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT edition_id, path FROM file WHERE edition_id IN ({}) ORDER BY id ASC",
        placeholders(edition_ids.len())
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| PortError::Storage(format!("batch_files prepare failed: {e}")))?;
    let rows = stmt
        .query_map(params_from_iter(edition_ids.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| PortError::Storage(format!("batch_files query failed: {e}")))?;
    for item in rows {
        let (eid, path) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        map.entry(eid).or_insert(path);
    }
    Ok(map)
}

fn batch_identifiers_by_edition(
    conn: &Connection,
    edition_ids: &[i64],
) -> Result<HashMap<i64, Vec<IdentifierRow>>, PortError> {
    let mut map: HashMap<i64, Vec<IdentifierRow>> = HashMap::new();
    if edition_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT edition_id, scheme, value FROM identifier WHERE edition_id IN ({}) ORDER BY id ASC",
        placeholders(edition_ids.len())
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| PortError::Storage(format!("batch_identifiers prepare failed: {e}")))?;
    let rows = stmt
        .query_map(params_from_iter(edition_ids.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                IdentifierRow {
                    scheme: row.get(1)?,
                    value: row.get(2)?,
                },
            ))
        })
        .map_err(|e| PortError::Storage(format!("batch_identifiers query failed: {e}")))?;
    for item in rows {
        let (eid, ident) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        map.entry(eid).or_default().push(ident);
    }
    Ok(map)
}

pub fn get_detail_conn(
    conn: &Connection,
    edition_id: i64,
) -> Result<Option<EditionDetail>, PortError> {
    let row = conn
        .query_row(
            "SELECT e.id, e.work_id, COALESCE(NULLIF(e.title,''), w.title, ''),
                    COALESCE(e.subtitle, ''), e.publisher, e.pub_year, e.pages,
                    e.format, COALESCE(e.language, w.language), w.description,
                    e.rating, COALESCE(e.read_status, 'unread')
             FROM active_edition e
             JOIN work w ON w.id = e.work_id
             WHERE e.id = ?1",
            params![edition_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<i32>>(5)?,
                    r.get::<_, Option<i32>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<f64>>(10)?,
                    r.get::<_, String>(11)?,
                ))
            },
        )
        .optional()
        .map_err(|e| PortError::Storage(format!("get_detail query failed: {e}")))?;

    let Some((
        id,
        work_id,
        title,
        subtitle,
        publisher,
        year,
        pages,
        format,
        language,
        description,
        rating,
        read_status,
    )) = row
    else {
        return Ok(None);
    };

    let authors = batch_authors_by_work(conn, &[work_id])?
        .remove(&work_id)
        .unwrap_or_default();
    let series_pair = batch_series_by_work(conn, &[work_id])?.remove(&work_id);
    let (series, series_position) = match series_pair {
        Some((s, pos)) => (Some(s), pos),
        None => (None, None),
    };
    let tags = batch_tags_by_edition(conn, &[id])?
        .remove(&id)
        .unwrap_or_default();
    let identifiers = batch_identifiers_by_edition(conn, &[id])?
        .remove(&id)
        .unwrap_or_default();

    let files = {
        let mut stmt = conn
            .prepare(
                "SELECT id, path, ext, size_bytes, sha256, mime, COALESCE(drm, 0), added_at, last_seen, o.kind, o.host
                 FROM file LEFT JOIN file_origin o ON o.file_id = file.id WHERE edition_id = ?1 ORDER BY id ASC",
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let res = stmt
            .query_map(params![id], |r| {
                Ok(FileRow {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    ext: r.get(2)?,
                    size: r.get(3)?,
                    sha256: r.get(4)?,
                    mime: r.get(5)?,
                    drm: r.get::<_, i64>(6)? != 0,
                    added_at: normalize_timestamp_opt(r.get(7)?),
                    last_seen: normalize_timestamp_opt(r.get(8)?),
                    origin: r.get(9)?,
                    download_host: r.get::<_, Option<String>>(10)?.filter(|host| mai_core::plugin::valid_host(host)),
                })
            })
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        res
    };

    let providers = {
        let mut stmt = conn
            .prepare(
                "SELECT provider, remote_id, score, fetched_at
                 FROM provider_hit WHERE edition_id = ?1 ORDER BY fetched_at DESC",
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let res = stmt
            .query_map(params![id], |r| {
                Ok(ProviderRow {
                    provider: r.get(0)?,
                    remote_id: r.get(1)?,
                    score: r.get(2)?,
                    fetched_at: normalize_timestamp_opt(r.get(3)?),
                })
            })
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        res
    };

    let external_ratings = {
        let mut stmt = conn
            .prepare(
                "SELECT source, average, count, scale, url, fetched_at
                 FROM external_rating WHERE edition_id = ?1 ORDER BY source ASC, fetched_at ASC",
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let res = stmt
            .query_map(params![id], |r| {
                Ok(ExternalRatingRow {
                    source: r.get(0)?,
                    average: r.get(1)?,
                    count: r.get(2)?,
                    scale: r.get(3)?,
                    url: r.get(4)?,
                    fetched_at: normalize_timestamp_opt(r.get(5)?),
                })
            })
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        res
    };

    let history = {
        let mut stmt = conn
            .prepare(
                "SELECT stage, provider, score, accepted, created_at
                 FROM match_event WHERE edition_id = ?1 ORDER BY created_at DESC",
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let res = stmt
            .query_map(params![id], |r| {
                Ok(HistoryRow {
                    stage: r.get(0)?,
                    provider: r.get(1)?,
                    score: r.get(2)?,
                    accepted: r.get::<_, i64>(3)? != 0,
                    created_at: normalize_timestamp_opt(r.get(4)?),
                })
            })
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        res
    };

    Ok(Some(EditionDetail {
        edition_id: id,
        work_id,
        title,
        subtitle,
        publisher,
        authors,
        year,
        pages,
        format,
        language,
        description,
        rating,
        read_status,
        series,
        series_position,
        tags,
        identifiers,
        files,
        providers,
        external_ratings,
        history,
        csl: crate::csl::csl_view_conn(conn, id)?.unwrap_or_default(),
    }))
}

pub fn validate_rating(rating: Option<f64>) -> Result<(), PortError> {
    if let Some(r) = rating {
        if !(0.0..=5.0).contains(&r) || r.is_nan() {
            return Err(PortError::InvalidInput(format!(
                "rating fora do intervalo [0, 5]: {r}"
            )));
        }
    }
    Ok(())
}

pub fn validate_read_status(status: &str) -> Result<(), PortError> {
    if status != "unread" && status != "read" {
        return Err(PortError::InvalidInput(format!(
            "read_status inválido: '{status}'"
        )));
    }
    Ok(())
}

pub fn set_work_authors_tx(
    conn: &Connection,
    work_id: i64,
    authors: &[String],
) -> Result<(), PortError> {
    conn.execute("DELETE FROM work_author WHERE work_id = ?1", params![work_id])
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let cleaned = clean_strings(authors);
    for name in cleaned {
        let author_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM author WHERE name = ?1",
                params![&name],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))?;

        let aid = match author_id {
            Some(id) => id,
            None => {
                conn.execute("INSERT INTO author(name) VALUES (?1)", params![&name])
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                conn.last_insert_rowid()
            }
        };
        conn.execute(
            "INSERT OR IGNORE INTO work_author(work_id, author_id, role) VALUES (?1, ?2, 'author')",
            params![work_id, aid],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    Ok(())
}

pub fn set_edition_tags_tx(
    conn: &Connection,
    edition_id: i64,
    tags: &[String],
) -> Result<(), PortError> {
    conn.execute("DELETE FROM book_tag WHERE edition_id = ?1", params![edition_id])
        .map_err(|e| PortError::Storage(e.to_string()))?;

    for name in clean_strings(tags) {
        let tag_id: Option<i64> = conn
            .query_row("SELECT id FROM tag WHERE name = ?1", params![&name], |r| r.get(0))
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))?;

        let tid = match tag_id {
            Some(id) => id,
            None => {
                conn.execute("INSERT INTO tag(name) VALUES (?1)", params![&name])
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
    Ok(())
}

pub fn set_edition_identifiers_tx(
    conn: &Connection,
    edition_id: i64,
    identifiers: &[(String, String)],
) -> Result<(), PortError> {
    let mut normalized = Vec::new();
    let mut seen = BTreeSet::new();
    for (s, v) in identifiers {
        let sc = s.trim();
        let vc = v.trim();
        if sc.is_empty() || vc.is_empty() {
            continue;
        }
        let key = (sc.to_string(), vc.to_string());
        if seen.insert(key.clone()) {
            normalized.push(key);
        }
    }

    for (scheme, value) in &normalized {
        let conflict: Option<i64> = conn
            .query_row(
                "SELECT edition_id FROM identifier WHERE scheme = ?1 AND value = ?2 AND edition_id != ?3",
                params![scheme, value, edition_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        if let Some(other_id) = conflict {
            return Err(PortError::Conflict(format!(
                "Identificador já está associado à edição {other_id}: {scheme}={value}"
            )));
        }
    }

    conn.execute(
        "DELETE FROM identifier WHERE edition_id = ?1",
        params![edition_id],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;

    for (scheme, value) in normalized {
        conn.execute(
            "INSERT INTO identifier(edition_id, scheme, value) VALUES (?1, ?2, ?3)",
            params![edition_id, scheme, value],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }

    Ok(())
}

pub fn set_work_series_tx(
    conn: &Connection,
    work_id: i64,
    series_name: Option<&str>,
    position: Option<f64>,
) -> Result<(), PortError> {
    let name: String = series_name
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    conn.execute("DELETE FROM series_entry WHERE work_id = ?1", params![work_id])
        .map_err(|e| PortError::Storage(e.to_string()))?;

    if name.is_empty() {
        return Ok(());
    }

    let series_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM series WHERE name = ?1",
            params![&name],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let sid = match series_id {
        Some(id) => id,
        None => {
            conn.execute("INSERT INTO series(name) VALUES (?1)", params![&name])
                .map_err(|e| PortError::Storage(e.to_string()))?;
            conn.last_insert_rowid()
        }
    };

    conn.execute(
        "INSERT INTO series_entry(series_id, work_id, position) VALUES (?1, ?2, ?3)",
        params![sid, work_id, position],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;
    Ok(())
}

pub fn update_edition_tx(
    conn: &Connection,
    edition_id: i64,
    patch: &BookPatch,
) -> Result<EditionDetail, PortError> {
    if let Some(rating_opt) = patch.rating {
        validate_rating(rating_opt)?;
    }
    if let Some(ref rs) = patch.read_status {
        validate_read_status(rs)?;
    }

    let work_id: Option<i64> = conn
        .query_row(
            "SELECT work_id FROM edition WHERE id = ?1",
            params![edition_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let Some(work_id) = work_id else {
        return Err(PortError::NotFound(format!("Edição {edition_id} não encontrada")));
    };

    let now = now_utc_sqlite();
    let searched_by = search_key_conn(conn, edition_id)?;

    if let Some(ref title) = patch.title {
        conn.execute(
            "UPDATE edition SET title = NULLIF(?1, ''), updated_at = ?2 WHERE id = ?3",
            params![title, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
        if !title.is_empty() {
            conn.execute(
                "UPDATE work SET title = ?1, sort_title = ?2, updated_at = ?3 WHERE id = ?4",
                params![title, normalize(title), &now, work_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        }
    }
    if let Some(ref subtitle) = patch.subtitle {
        conn.execute(
            "UPDATE edition SET subtitle = NULLIF(?1, ''), updated_at = ?2 WHERE id = ?3",
            params![subtitle, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(ref publisher) = patch.publisher {
        conn.execute(
            "UPDATE edition SET publisher = NULLIF(?1, ''), updated_at = ?2 WHERE id = ?3",
            params![publisher, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(pub_year) = patch.pub_year {
        conn.execute(
            "UPDATE edition SET pub_year = ?1, updated_at = ?2 WHERE id = ?3",
            params![pub_year, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(pages) = patch.pages {
        conn.execute(
            "UPDATE edition SET pages = ?1, updated_at = ?2 WHERE id = ?3",
            params![pages, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(ref language) = patch.language {
        conn.execute(
            "UPDATE edition SET language = NULLIF(?1, ''), updated_at = ?2 WHERE id = ?3",
            params![language, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
        conn.execute(
            "UPDATE work SET language = NULLIF(?1, ''), updated_at = ?2 WHERE id = ?3",
            params![language, &now, work_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(ref description) = patch.description {
        conn.execute(
            "UPDATE work SET description = ?1, updated_at = ?2 WHERE id = ?3",
            params![description, &now, work_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(rating_opt) = patch.rating {
        conn.execute(
            "UPDATE edition SET rating = ?1, updated_at = ?2 WHERE id = ?3",
            params![rating_opt, &now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if let Some(ref rs) = patch.read_status {
        crate::reading::apply_legacy_read_status_tx(conn, edition_id, rs)?;
    }
    if let Some(value) = patch.rating {
        crate::reading::save_latest_rating(conn, edition_id, value)?;
    }
    if let Some(ref authors) = patch.authors {
        set_work_authors_tx(conn, work_id, authors)?;
    }
    if let Some(ref tags) = patch.tags {
        set_edition_tags_tx(conn, edition_id, tags)?;
    }
    if let Some(ref idents) = patch.identifiers {
        set_edition_identifiers_tx(conn, edition_id, idents)?;
    }
    if patch.series.is_some() || patch.series_position.is_some() {
        let current_series = if let Some(ref s) = patch.series {
            s.clone()
        } else {
            batch_series_by_work(conn, &[work_id])?
                .remove(&work_id)
                .map(|(n, _)| n)
        };
        let current_pos = if let Some(p) = patch.series_position {
            p
        } else {
            batch_series_by_work(conn, &[work_id])?
                .remove(&work_id)
                .and_then(|(_, p)| p)
        };
        set_work_series_tx(conn, work_id, current_series.as_deref(), current_pos)?;
    }

    // Toda edição pela pessoa marca a edição, inclusive autores, marcadores, identificadores e
    // série: é o que impede a busca automática de trocar o que foi corrigido.
    if *patch != BookPatch::default() {
        conn.execute("UPDATE edition SET updated_at = ?1 WHERE id = ?2", params![&now, edition_id])
            .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    if search_key_conn(conn, edition_id)? != searched_by {
        back_to_pending_tx(conn, edition_id)?;
    }

    let work_changed = patch.title.is_some()
        || patch.language.is_some()
        || patch.authors.is_some()
        || patch.series.is_some()
        || patch.series_position.is_some();

    if work_changed {
        let mut stmt = conn
            .prepare("SELECT id FROM edition WHERE work_id = ?1")
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let sibling_ids = stmt
            .query_map(params![work_id], |r| r.get::<_, i64>(0))
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        for eid in sibling_ids {
            FtsIndexer::upsert_for_edition_tx(conn, eid)?;
        }
    } else {
        FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
    }

    get_detail_conn(conn, edition_id)?
        .ok_or_else(|| PortError::NotFound(format!("Edição {edition_id} não encontrada")))
}

/// Registra uma obra e sua edição sem exigir um arquivo. O chamador controla a transação.
pub fn register_edition_tx(conn: &Connection, title: &str, metadata: &BookPatch) -> Result<i64, PortError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(PortError::InvalidInput("título obrigatório".into()));
    }
    conn.execute(
        "INSERT INTO work(title, sort_title) VALUES (?1, ?2)",
        params![title, normalize(title)],
    ).map_err(|e| PortError::Storage(e.to_string()))?;
    let work_id = conn.last_insert_rowid();
    conn.execute("INSERT INTO edition(work_id, title) VALUES (?1, ?2)", params![work_id, title])
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let edition_id = conn.last_insert_rowid();
    update_edition_tx(conn, edition_id, metadata)?;
    Ok(edition_id)
}

/// `cover_path` e `created_at` de uma edição. A pasta de capas se nomeia pelos dois.
pub type CoverState = (Option<String>, Option<String>);

/// Estado da capa da edição, ou `None` se ela não existe.
pub fn cover_state_conn(conn: &Connection, edition_id: i64) -> Result<Option<CoverState>, PortError> {
    conn.query_row("SELECT cover_path, created_at FROM edition WHERE id = ?1", params![edition_id], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
    })
    .optional()
    .map_err(|e| PortError::Storage(e.to_string()))
}

/// Edições com endereço de capa e sem arquivo de capa, as mais recentes primeiro: `(id, cover_url)`.
pub fn editions_missing_cover_conn(conn: &Connection, limit: usize) -> Result<Vec<(i64, String)>, PortError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, cover_url FROM edition
             WHERE cover_path IS NULL AND NULLIF(TRIM(cover_url), '') IS NOT NULL
             ORDER BY id DESC LIMIT ?1",
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let rows = stmt
        .query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    rows.collect::<Result<_, _>>().map_err(|e| PortError::Storage(e.to_string()))
}

/// Grava (ou limpa) o `cover_path`. Devolve quantas linhas mudaram (0 se a edição não existe).
pub fn set_cover_path_tx(conn: &Connection, edition_id: i64, path: Option<&str>) -> Result<usize, PortError> {
    conn.execute(
        "UPDATE edition SET cover_path = ?1, updated_at = ?2 WHERE id = ?3",
        params![path, now_utc_sqlite(), edition_id],
    )
    .map_err(|e| PortError::Storage(e.to_string()))
}

pub fn update_editions_bulk_tx(conn: &Connection, bulk: &BulkUpdate) -> Result<usize, PortError> {
    if bulk.rating_set {
        validate_rating(bulk.rating)?;
    }
    if let Some(ref rs) = bulk.read_status {
        validate_read_status(rs)?;
    }

    let ids: Vec<i64> = bulk.edition_ids.iter().copied().filter(|&id| id > 0).collect();
    if ids.is_empty() {
        return Ok(0);
    }

    let now = now_utc_sqlite();
    let mut updated = 0usize;

    for edition_id in ids {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM edition WHERE id = ?1)",
                params![edition_id],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !exists {
            continue;
        }

        if let Some(ref tags) = bulk.tags {
            if bulk.merge_tags {
                let existing = batch_tags_by_edition(conn, &[edition_id])?
                    .remove(&edition_id)
                    .unwrap_or_default();
                let mut merged = existing;
                merged.extend(tags.iter().cloned());
                set_edition_tags_tx(conn, edition_id, &merged)?;
            } else {
                set_edition_tags_tx(conn, edition_id, tags)?;
            }
        }

        if let Some(ref rs) = bulk.read_status {
            crate::reading::apply_legacy_read_status_tx(conn, edition_id, rs)?;
        }

        if bulk.rating_set {
            conn.execute(
                "UPDATE edition SET rating = ?1, updated_at = ?2 WHERE id = ?3",
                params![bulk.rating, &now, edition_id],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
            crate::reading::save_latest_rating(conn, edition_id, bulk.rating)?;
        }

        conn.execute(
            "UPDATE edition SET updated_at = ?1 WHERE id = ?2",
            params![&now, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

        FtsIndexer::upsert_for_edition_tx(conn, edition_id)?;
        updated += 1;
    }

    Ok(updated)
}

pub fn delete_editions_tx(
    conn: &Connection,
    edition_ids: &[i64],
) -> Result<(usize, Vec<String>), PortError> {
    let ids: Vec<i64> = edition_ids.iter().copied().filter(|&id| id > 0).collect();
    if ids.is_empty() {
        return Ok((0, Vec::new()));
    }

    let mut deleted = 0usize;
    let mut paths = Vec::new();

    for edition_id in ids {
        let work_id: Option<i64> = conn
            .query_row(
                "SELECT work_id FROM edition WHERE id = ?1",
                params![edition_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let Some(work_id) = work_id else {
            continue;
        };

        let mut stmt = conn
            .prepare("SELECT path FROM file WHERE edition_id = ?1
                      AND NOT EXISTS (SELECT 1 FROM file_origin WHERE file_id = file.id AND kind = 'linked')")
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let file_paths = stmt
            .query_map(params![edition_id], |r| r.get::<_, String>(0))
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        paths.extend(file_paths);

        conn.execute("DELETE FROM file WHERE edition_id = ?1", params![edition_id])
            .map_err(|e| PortError::Storage(e.to_string()))?;
        conn.execute("DELETE FROM edition WHERE id = ?1", params![edition_id])
            .map_err(|e| PortError::Storage(e.to_string()))?;
        FtsIndexer::delete_for_edition_tx(conn, edition_id)?;

        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM edition WHERE work_id = ?1",
                params![work_id],
                |r| r.get(0),
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        if remaining == 0 {
            conn.execute("DELETE FROM work WHERE id = ?1", params![work_id])
                .map_err(|e| PortError::Storage(e.to_string()))?;
        }

        deleted += 1;
    }

    Ok((deleted, paths))
}

pub fn list_pending_reviews_conn(
    conn: &Connection,
    min_score: f64,
    max_score: f64,
    inclusive_max: bool,
    limit: usize,
    offset: usize,
) -> Result<(i64, Vec<ReviewItem>), PortError> {
    let cmp_op = if inclusive_max { "<=" } else { "<" };
    let count_sql = format!(
        "SELECT COUNT(*) FROM identify_result
         WHERE edition_id NOT IN (SELECT edition_id FROM trash) AND auto_accepted = 0 AND top_score >= ?1 AND top_score {cmp_op} ?2"
    );
    let total: i64 = conn
        .query_row(&count_sql, params![min_score, max_score], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let list_sql = format!(
        "SELECT ir.edition_id, COALESCE(w.title, e.title, ''), e.title,
                CAST(ROUND(ir.top_score * 1000.0) AS INTEGER), ir.candidates_json
         FROM identify_result ir
         JOIN active_edition e ON e.id = ir.edition_id
         LEFT JOIN work w ON w.id = e.work_id
         WHERE ir.auto_accepted = 0 AND ir.top_score >= ?1 AND ir.top_score {cmp_op} ?2
         ORDER BY ir.created_at ASC, ir.edition_id ASC
         LIMIT ?3 OFFSET ?4"
    );
    let mut stmt = conn
        .prepare(&list_sql)
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let rows = stmt
        .query_map(
            params![min_score, max_score, limit as i64, offset as i64],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let eids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    let files = batch_primary_file_by_edition(conn, &eids)?;

    let items = rows
        .into_iter()
        .map(|(eid, work_title, edition_title, top_score_thousandths, candidates_json)| ReviewItem {
            edition_id: eid,
            work_title,
            edition_title,
            top_score_thousandths,
            file_path: files.get(&eid).cloned(),
            auto_accepted: false,
            candidates_json,
        })
        .collect();

    Ok((total, items))
}

fn clean_strings(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in values {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Revisão manual e mesclagem (SPEC P3). Todas as funções `_tx` rodam dentro da transação do chamador
// (`DbPool::write_immediate`): qualquer erro desfaz tudo.
// ---------------------------------------------------------------------------------------------

/// Aplica um candidato escolhido (dados da edição, `cover_url` se vazio, `provider_hit`, busca) numa transação só.
/// É o que a rota de provedores e a de revisão usavam em passos separados.
pub fn apply_candidate_tx(
    conn: &Connection,
    edition_id: i64,
    cand: &mai_core::domain::Candidate,
    score: f64,
) -> Result<(), PortError> {
    let identifiers: Vec<(String, String)> =
        cand.ids.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let patch = BookPatch {
        title: cand.title.clone(),
        publisher: cand.publisher.clone(),
        pub_year: cand.year,
        pages: cand.pages,
        language: cand.language.clone(),
        authors: (!cand.authors.is_empty()).then(|| cand.authors.clone()),
        tags: (!cand.categories.is_empty()).then(|| cand.categories.clone()),
        identifiers: (!identifiers.is_empty()).then_some(identifiers),
        series: cand.series.clone().map(Some),
        series_position: cand.series_position.map(Some),
        ..Default::default()
    };
    update_edition_tx(conn, edition_id, &patch)?;

    let remote_id = cand.ids.values().next().cloned();
    let payload_json = cand.payload_json.clone().unwrap_or_else(|| "{}".to_string());
    if let Some(ref cover) = cand.cover_url {
        conn.execute(
            "UPDATE edition SET cover_url = COALESCE(cover_url, ?1) WHERE id = ?2",
            params![cover, edition_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM provider_hit WHERE edition_id = ?1 AND provider = ?2 LIMIT 1",
            params![edition_id, &cand.source],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;
    if let Some(hit_id) = existing {
        conn.execute(
            "UPDATE provider_hit SET remote_id = ?1, payload_json = ?2, score = ?3, fetched_at = CURRENT_TIMESTAMP WHERE id = ?4",
            params![remote_id, payload_json, score, hit_id],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    } else {
        conn.execute(
            "INSERT INTO provider_hit(edition_id, provider, remote_id, payload_json, score) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![edition_id, &cand.source, remote_id, payload_json, score],
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    save_candidate_rating_tx(conn, edition_id, cand)?;
    FtsIndexer::upsert_for_edition_tx(conn, edition_id)
}

/// Ratings públicos do catálogo, independentes da avaliação pessoal da edição.
pub(crate) fn save_candidate_rating_tx(
    conn: &Connection,
    edition_id: i64,
    cand: &mai_core::domain::Candidate,
) -> Result<(), PortError> {
    let Some(payload) = cand
        .payload_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
    else {
        return Ok(());
    };
    let (source, average, count, url) = match cand.source.as_str() {
        "google_books" => {
            let info = &payload["volumeInfo"];
            let id = payload["id"].as_str().filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            });
            (
                "Google Books",
                info["averageRating"].as_f64(),
                info["ratingsCount"].as_i64(),
                id.map(|id| format!("https://books.google.com/books?id={id}")),
            )
        }
        "openlibrary" => {
            let key = payload["key"]
                .as_str()
                .or_else(|| payload["work_key"].as_str());
            let work = key.and_then(|s| s.rsplit('/').next()).filter(|s| {
                s.starts_with("OL")
                    && s.ends_with('W')
                    && s.len() > 3
                    && s[2..s.len() - 1].bytes().all(|b| b.is_ascii_digit())
            });
            (
                "Open Library",
                payload["ratings_average"].as_f64(),
                payload["ratings_count"].as_i64(),
                work.map(|id| format!("https://openlibrary.org/works/{id}")),
            )
        }
        _ => return Ok(()),
    };
    let average = average.filter(|v| v.is_finite() && (0.0..=5.0).contains(v));
    let count = count.filter(|v| *v >= 0);
    if average.is_none() && count.is_none() {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO external_rating(edition_id, source, average, count, scale, url)
         VALUES (?1, ?2, ?3, ?4, 5, ?5)
         ON CONFLICT(edition_id, source) DO UPDATE SET
           average = excluded.average, count = excluded.count, url = excluded.url,
           fetched_at = CURRENT_TIMESTAMP",
        params![edition_id, source, average, count, url],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;
    Ok(())
}

/// O que se faz com um item da fila de revisão.
#[derive(Debug, Clone, Copy)]
pub enum ReviewChoice<'a> {
    /// Candidato de `identify_result.candidates_json`, pelo índice.
    Candidate(usize),
    /// Recusa todos: o item sai da fila e o livro fica como está.
    Reject,
    /// Correção à mão: o patch é aplicado e o item sai da fila com `chosen_provider = 'manual'`.
    Manual(&'a BookPatch),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewResolved {
    /// `accepted`, `rejected` ou `manual`.
    pub status: &'static str,
    pub provider: Option<String>,
}

fn candidate_from_json(value: &serde_json::Value) -> mai_core::domain::Candidate {
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(String::from);
    let list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(|v| v.as_array())
            .map(|items| items.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    mai_core::domain::Candidate {
        source: text("provider").unwrap_or_else(|| "unknown".to_string()),
        title: text("title"),
        authors: list("authors"),
        year: value.get("year").and_then(|v| v.as_i64()).map(|n| n as i32),
        publisher: text("publisher"),
        language: text("language"),
        ids: value
            .get("ids")
            .and_then(|v| v.as_object())
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default(),
        cover_url: text("cover_url"),
        pages: value.get("pages").and_then(|v| v.as_i64()).map(|n| n as i32),
        author_ids: Default::default(),
        categories: list("categories"),
        series: text("series"),
        series_position: value.get("series_position").and_then(|v| v.as_f64()),
        payload_json: value.get("payload").map(|v| v.to_string()),
    }
}

/// Resolve um item da fila de revisão numa transação só. Erros que não mudam nada: `NotFound` (sem item) e
/// `InvalidInput` (candidatos ilegíveis ou índice fora da lista).
pub fn resolve_review_tx(
    conn: &Connection,
    edition_id: i64,
    choice: ReviewChoice<'_>,
) -> Result<ReviewResolved, PortError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT candidates_json FROM identify_result WHERE edition_id = ?1",
            params![edition_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let Some(raw) = raw else {
        return Err(PortError::NotFound("Revisão não encontrada para esta edição".into()));
    };
    let mark = |provider: &str| -> Result<(), PortError> {
        conn.execute(
            "UPDATE identify_result SET auto_accepted = 1, chosen_provider = ?1 WHERE edition_id = ?2",
            params![provider, edition_id],
        )
        .map(|_| ())
        .map_err(|e| PortError::Storage(e.to_string()))
    };
    match choice {
        ReviewChoice::Reject => {
            mark("rejected")?;
            Ok(ReviewResolved { status: "rejected", provider: None })
        }
        ReviewChoice::Manual(patch) => {
            update_edition_tx(conn, edition_id, patch)?;
            mark("manual")?;
            Ok(ReviewResolved { status: "manual", provider: None })
        }
        ReviewChoice::Candidate(index) => {
            let candidates: Vec<serde_json::Value> = serde_json::from_str(&raw)
                .map_err(|_| PortError::InvalidInput("candidates_json inválido".into()))?;
            let Some(chosen) = candidates.get(index) else {
                return Err(PortError::InvalidInput("candidate_index fora do intervalo".into()));
            };
            let chosen = mai_core::domain::normalize_candidate_entry(chosen);
            let score = chosen.get("score").and_then(|v| v.as_f64()).unwrap_or(1.0);
            let candidate = candidate_from_json(&chosen);
            apply_candidate_tx(conn, edition_id, &candidate, score)?;
            mark(&candidate.source)?;
            Ok(ReviewResolved { status: "accepted", provider: Some(candidate.source) })
        }
    }
}

/// O que a mesclagem moveu, para a tela contar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MergeSummary {
    pub files: usize,
    pub readings: usize,
    pub identifiers: usize,
    pub work_deleted: bool,
}

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

fn count_where(conn: &Connection, sql: &str, edition_id: i64) -> Result<i64, PortError> {
    conn.query_row(sql, params![edition_id], |r| r.get(0)).map_err(storage)
}

/// Por que uma mesclagem é recusada antes de mudar qualquer coisa.
pub const MERGE_BUSY_ORGANIZER: &str = "organizador em andamento nesta edição";
pub const MERGE_SAME_EDITION: &str = "escolha duas edições diferentes";

/// Confere se a mesclagem é possível, sem mudar nada. Devolve as obras de A e de B.
/// Recusa A = B, edição inexistente e organização em andamento (`moving`, `rolling_back`, manifesto `applying`
/// ou `rolling_back`) em qualquer das duas.
pub fn check_mergeable_conn(conn: &Connection, keep_id: i64, drop_id: i64) -> Result<(i64, i64), PortError> {
    if keep_id == drop_id {
        return Err(PortError::InvalidInput(MERGE_SAME_EDITION.into()));
    }
    let work_of = |id: i64| -> Result<i64, PortError> {
        conn.query_row("SELECT work_id FROM active_edition WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(storage)?
            .ok_or_else(|| PortError::NotFound(format!("Edição {id} não encontrada")))
    };
    let works = (work_of(keep_id)?, work_of(drop_id)?);
    // Uma organização rodando (ou parada no meio) nestas edições: mexer nelas quebraria o desfazer.
    let busy: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM organize_op o JOIN organize_manifest m ON m.id = o.manifest_id
              WHERE o.edition_id IN (?1, ?2)
                AND (o.status IN ('moving', 'rolling_back') OR m.status IN ('applying', 'rolling_back'))",
            params![keep_id, drop_id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    if busy > 0 {
        return Err(PortError::Conflict(MERGE_BUSY_ORGANIZER.into()));
    }
    Ok(works)
}

/// Mescla a edição `drop_id` (B) na edição `keep_id` (A), que fica. Uma transação, nenhuma operação de disco:
/// os arquivos em disco ficam onde estão e só o registro de B some.
pub fn merge_editions_tx(conn: &Connection, keep_id: i64, drop_id: i64) -> Result<MergeSummary, PortError> {
    let (keep_work, drop_work) = check_mergeable_conn(conn, keep_id, drop_id)?;

    let now = now_utc_sqlite();
    let mut summary = MergeSummary { files: 0, readings: 0, identifiers: 0, work_deleted: false };

    // Arquivos: só os registros; nada em disco.
    summary.files = conn
        .execute("UPDATE file SET edition_id = ?1 WHERE edition_id = ?2", params![keep_id, drop_id])
        .map_err(storage)?;

    // Leituras. Primeiro desloca os números para longe, para nunca violar UNIQUE(edition_id, number) nem
    // number >= 1; depois junta; depois renumera 1..n por data, mantendo os ids.
    summary.readings = count_where(conn, "SELECT COUNT(*) FROM reading WHERE edition_id = ?1", drop_id)? as usize;
    let offset: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(number), 0) FROM reading WHERE edition_id IN (?1, ?2)",
            params![keep_id, drop_id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    conn.execute("UPDATE reading SET number = number + ?1 WHERE edition_id = ?2", params![offset, keep_id])
        .map_err(storage)?;
    conn.execute(
        "UPDATE reading SET edition_id = ?1, number = number + ?2 WHERE edition_id = ?3",
        params![keep_id, 2 * offset, drop_id],
    )
    .map_err(storage)?;
    let top: i64 = conn
        .query_row("SELECT COALESCE(MAX(number), 0) FROM reading WHERE edition_id = ?1", params![keep_id], |r| r.get(0))
        .map_err(storage)?;
    // Depois deste passo todo número é maior que `top`, e `top` >= quantidade: 1..n fica livre.
    conn.execute("UPDATE reading SET number = number + ?1 WHERE edition_id = ?2", params![top, keep_id])
        .map_err(storage)?;
    let ordered: Vec<i64> = {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM reading WHERE edition_id = ?1
                  ORDER BY started_on IS NULL, started_on, finished_on IS NULL, finished_on, created_at, id",
            )
            .map_err(storage)?;
        let rows = stmt.query_map(params![keep_id], |r| r.get(0)).map_err(storage)?;
        rows.collect::<Result<Vec<i64>, _>>().map_err(storage)?
    };
    for (index, id) in ordered.iter().enumerate() {
        conn.execute("UPDATE reading SET number = ?1 WHERE id = ?2", params![index as i64 + 1, id]).map_err(storage)?;
    }
    // A coluna antiga acompanha o status da leitura mais recente (RN-02), como no resto do código.
    if let Some(status) = crate::reading::status_for_edition_conn(conn, keep_id)? {
        let legacy = if status == mai_core::reading::ReadingStatus::Read { "read" } else { "unread" };
        conn.execute("UPDATE edition SET read_status = ?1 WHERE id = ?2", params![legacy, keep_id]).map_err(storage)?;
    }

    // Marcadores e coleções: união.
    conn.execute(
        "INSERT OR IGNORE INTO book_tag(edition_id, tag_id) SELECT ?1, tag_id FROM book_tag WHERE edition_id = ?2",
        params![keep_id, drop_id],
    )
    .map_err(storage)?;
    conn.execute(
        "INSERT OR IGNORE INTO collection_item(collection_id, edition_id, added_at)
         SELECT collection_id, ?1, added_at FROM collection_item WHERE edition_id = ?2",
        params![keep_id, drop_id],
    )
    .map_err(storage)?;

    // Identificadores: a unicidade é por (esquema, valor) no acervo todo, então só trocam de dono.
    summary.identifiers = conn
        .execute("UPDATE identifier SET edition_id = ?1 WHERE edition_id = ?2", params![keep_id, drop_id])
        .map_err(storage)?;

    // Campos da edição: os vazios de A recebem os de B; os preenchidos ficam.
    conn.execute(
        "UPDATE edition SET
           title      = COALESCE(NULLIF(title, ''),      (SELECT NULLIF(title, '')      FROM edition WHERE id = ?2)),
           subtitle   = COALESCE(NULLIF(subtitle, ''),   (SELECT NULLIF(subtitle, '')   FROM edition WHERE id = ?2)),
           publisher  = COALESCE(NULLIF(publisher, ''),  (SELECT NULLIF(publisher, '')  FROM edition WHERE id = ?2)),
           format     = COALESCE(NULLIF(format, ''),     (SELECT NULLIF(format, '')     FROM edition WHERE id = ?2)),
           language   = COALESCE(NULLIF(language, ''),   (SELECT NULLIF(language, '')   FROM edition WHERE id = ?2)),
           cover_path = COALESCE(NULLIF(cover_path, ''), (SELECT NULLIF(cover_path, '') FROM edition WHERE id = ?2)),
           cover_url  = COALESCE(NULLIF(cover_url, ''),  (SELECT NULLIF(cover_url, '')  FROM edition WHERE id = ?2)),
           pub_year   = COALESCE(pub_year, (SELECT pub_year FROM edition WHERE id = ?2)),
           pages      = COALESCE(pages,    (SELECT pages    FROM edition WHERE id = ?2)),
           rating     = COALESCE(rating,   (SELECT rating   FROM edition WHERE id = ?2)),
           -- CSL: só o que está vazio em A; o tipo vem junto com o registro. A chave de citação de B não vem
           -- (B ainda existe aqui e o índice é único).
           -- O registro mínimo de A (sem título) dá lugar ao de B.
           item_type  = CASE WHEN (csl_json IS NULL OR json_extract(csl_json, '$.title') IS NULL)
                             AND (SELECT csl_json FROM edition WHERE id = ?2) IS NOT NULL
                        THEN (SELECT item_type FROM edition WHERE id = ?2) ELSE item_type END,
           csl_json   = CASE WHEN csl_json IS NULL OR json_extract(csl_json, '$.title') IS NULL
                        THEN COALESCE((SELECT csl_json FROM edition WHERE id = ?2), csl_json) ELSE csl_json END,
           container_title = COALESCE(NULLIF(container_title, ''), (SELECT NULLIF(container_title, '') FROM edition WHERE id = ?2)),
           issued     = COALESCE(issued, (SELECT issued FROM edition WHERE id = ?2)),
           volume     = COALESCE(NULLIF(volume, ''), (SELECT NULLIF(volume, '') FROM edition WHERE id = ?2)),
           issue      = COALESCE(NULLIF(issue, ''),  (SELECT NULLIF(issue, '')  FROM edition WHERE id = ?2)),
           page       = COALESCE(NULLIF(page, ''),   (SELECT NULLIF(page, '')   FROM edition WHERE id = ?2)),
           updated_at = ?3
         WHERE id = ?1",
        params![keep_id, drop_id, now],
    )
    .map_err(storage)?;

    // Obra: só quando as edições são de obras diferentes.
    if keep_work != drop_work {
        conn.execute(
            "UPDATE work SET
               description = COALESCE(NULLIF(description, ''), (SELECT NULLIF(description, '') FROM work WHERE id = ?2)),
               language    = COALESCE(NULLIF(language, ''),    (SELECT NULLIF(language, '')    FROM work WHERE id = ?2)),
               updated_at  = ?3
             WHERE id = ?1",
            params![keep_work, drop_work, now],
        )
        .map_err(storage)?;
        if count_where(conn, "SELECT COUNT(*) FROM work_author WHERE work_id = ?1", keep_work)? == 0 {
            conn.execute(
                "INSERT OR IGNORE INTO work_author(work_id, author_id, role)
                 SELECT ?1, author_id, role FROM work_author WHERE work_id = ?2",
                params![keep_work, drop_work],
            )
            .map_err(storage)?;
        }
        if count_where(conn, "SELECT COUNT(*) FROM series_entry WHERE work_id = ?1", keep_work)? == 0 {
            conn.execute(
                "INSERT OR IGNORE INTO series_entry(series_id, work_id, position)
                 SELECT series_id, ?1, position FROM series_entry WHERE work_id = ?2",
                params![keep_work, drop_work],
            )
            .map_err(storage)?;
        }
    }

    // Dados de provedor: passam para A quando A não tem o mesmo provedor ou fonte.
    conn.execute(
        "UPDATE provider_hit SET edition_id = ?1
          WHERE edition_id = ?2 AND provider NOT IN (SELECT provider FROM provider_hit WHERE edition_id = ?1)",
        params![keep_id, drop_id],
    )
    .map_err(storage)?;
    conn.execute(
        "UPDATE external_rating SET edition_id = ?1
          WHERE edition_id = ?2 AND source NOT IN (SELECT source FROM external_rating WHERE edition_id = ?1)",
        params![keep_id, drop_id],
    )
    .map_err(storage)?;
    // A revisão de B se resolve com a mesclagem.
    conn.execute("DELETE FROM identify_result WHERE edition_id = ?1", params![drop_id]).map_err(storage)?;
    conn.execute("DELETE FROM match_event WHERE edition_id = ?1", params![drop_id]).map_err(storage)?;

    // Organizador: reaponta ANTES de apagar B. O ON DELETE CASCADE apagaria as operações dos manifestos
    // aplicados e quebraria o desfazer.
    conn.execute("UPDATE organize_op SET edition_id = ?1 WHERE edition_id = ?2", params![keep_id, drop_id])
        .map_err(storage)?;

    crate::graph::merge(conn,keep_id,drop_id)?;
    conn.execute("UPDATE annotation SET edition_id = ?1, revision=revision+1 WHERE edition_id = ?2", params![keep_id, drop_id]).map_err(storage)?;
    conn.execute("UPDATE reference_note SET edition_id = ?1 WHERE edition_id = ?2", params![keep_id, drop_id]).map_err(storage)?;
    conn.execute("DELETE FROM edition WHERE id = ?1", params![drop_id]).map_err(storage)?;
    // Com B apagado, A ganha a chave de citação se recebeu o registro dele.
    crate::csl::ensure_key_from_record_tx(conn, keep_id)?;
    if keep_work != drop_work {
        let removed = conn
            .execute(
                "DELETE FROM work WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM edition WHERE work_id = ?1)",
                params![drop_work],
            )
            .map_err(storage)?;
        summary.work_deleted = removed > 0;
    }

    // A busca de A muda com os marcadores, autores e série que vieram; a de B sai.
    FtsIndexer::upsert_for_edition_tx(conn, keep_id)?;
    FtsIndexer::delete_for_edition_tx(conn, drop_id)?;
    Ok(summary)
}

/// Todos os livros como a sugestão de duplicatas os vê (título e primeiro autor) e o ano, para a lista da tela.
pub fn book_keys_conn(
    conn: &Connection,
) -> Result<Vec<(mai_core::duplicates::BookKey, Option<i32>)>, PortError> {
    let mut first_author: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT wa.work_id, a.name FROM work_author wa JOIN author a ON a.id = wa.author_id
                  ORDER BY wa.work_id, wa.rowid",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(storage)?;
        for row in rows {
            let (work_id, name) = row.map_err(storage)?;
            first_author.entry(work_id).or_insert(name);
        }
    }
    let mut stmt = conn
        .prepare(
            "SELECT e.id, e.work_id, COALESCE(NULLIF(e.title, ''), w.title, ''), e.pub_year
               FROM edition e LEFT JOIN work w ON w.id = e.work_id ORDER BY e.id",
        )
        .map_err(storage)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<i32>>(3)?))
        })
        .map_err(storage)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, work_id, title, year) = row.map_err(storage)?;
        let authors = first_author.get(&work_id).cloned().into_iter().collect();
        out.push((mai_core::duplicates::BookKey { id, title, authors }, year));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{apply_structure, configure_connection};

    fn fresh_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        apply_structure(&conn).unwrap();
        conn
    }

    #[test]
    fn public_rating_is_stored_separately_from_personal_rating() {
        let conn = fresh_conn();
        conn.execute_batch("INSERT INTO work(id,title) VALUES (1,'Livro'); INSERT INTO edition(id,work_id,title,rating) VALUES (1,1,'Livro',4.5);").unwrap();
        let candidate = mai_core::domain::Candidate {
            source: "google_books".into(),
            title: None,
            authors: vec![],
            year: None,
            publisher: None,
            language: None,
            ids: Default::default(),
            cover_url: None,
            pages: None,
            author_ids: Default::default(),
            categories: vec![],
            series: None,
            series_position: None,
            payload_json: Some(
                r#"{"id":"abc_12","volumeInfo":{"averageRating":4.2,"ratingsCount":37}}"#.into(),
            ),
        };
        save_candidate_rating_tx(&conn, 1, &candidate).unwrap();
        save_candidate_rating_tx(&conn, 1, &candidate).unwrap();
        let detail = get_detail_conn(&conn, 1).unwrap().unwrap();
        assert_eq!(detail.rating, Some(4.5));
        assert_eq!(detail.external_ratings.len(), 1);
        assert_eq!(detail.external_ratings[0].average, Some(4.2));
        assert_eq!(detail.external_ratings[0].count, Some(37));
        assert_eq!(
            detail.external_ratings[0].url.as_deref(),
            Some("https://books.google.com/books?id=abc_12")
        );
    }

    /// A (id 1) e B (id 2) em obras diferentes, com um pouco de tudo que a mesclagem mexe.
    fn two_editions() -> Connection {
        let conn = fresh_conn();
        conn.execute_batch(
            "INSERT INTO work(id,title) VALUES (1,'Alfa');
             INSERT INTO work(id,title,description) VALUES (2,'Alfa B','Descrição B');
             INSERT INTO edition(id,work_id,title,pages) VALUES (1,1,'Alfa',100);
             INSERT INTO edition(id,work_id,title,publisher,pages,rating,cover_path,cover_url)
               VALUES (2,2,'Alfa','Pub B',200,4.5,'/dados/capas/e2-1/aaaaaaaaaaaaaaaa.png','https://x.test/c.png');
             INSERT INTO author(id,name) VALUES (1,'Autor B');
             INSERT INTO work_author(work_id,author_id) VALUES (2,1);
             INSERT INTO series(id,name) VALUES (1,'Série B');
             INSERT INTO series_entry(series_id,work_id,position) VALUES (1,2,3);
             INSERT INTO file(id,edition_id,path) VALUES (1,1,'/a/a.pdf'),(2,2,'/b/b.pdf');
             INSERT INTO reading(id,edition_id,number,status,started_on,finished_on)
               VALUES (10,1,1,'read','2024-02-01','2024-03-01'),
                      (20,2,1,'read','2023-01-01','2023-02-01'),
                      (21,2,2,'reading','2025-01-01',NULL);
             INSERT INTO tag(id,name) VALUES (1,'x'),(2,'y');
             INSERT INTO book_tag(edition_id,tag_id) VALUES (1,1),(2,1),(2,2);
             INSERT INTO collection(id,name) VALUES (1,'Favoritos');
             INSERT INTO collection_item(collection_id,edition_id) VALUES (1,2);
             INSERT INTO identifier(edition_id,scheme,value) VALUES (1,'ISBN13','9780000000001'),
               (2,'ISBN13','9780000000002'),(2,'OCLC','77');
             INSERT INTO provider_hit(id,edition_id,provider,remote_id,payload_json)
               VALUES (1,1,'openlibrary','ol-a','{}'),(2,2,'openlibrary','ol-b','{}'),(3,2,'google','g-b','{}');
             INSERT INTO external_rating(edition_id,source,average) VALUES (1,'gr',4.0),(2,'gr',3.0),(2,'ol',5.0);
             INSERT INTO identify_result(edition_id,auto_accepted,top_score,candidates_json)
               VALUES (1,0,0.7,'[]'),(2,0,0.7,'[]');
             INSERT INTO match_event(edition_id,stage,provider,candidate_rank,score,accepted)
               VALUES (1,'s','p',0,0.7,0),(2,'s','p',0,0.7,0);
             INSERT INTO organize_manifest(id,template,root,status) VALUES (1,'{title}','/r','applied');
             INSERT INTO organize_op(id,manifest_id,edition_id,src_path,dst_path,status)
               VALUES (1,1,2,'/b/b.pdf','/r/b.pdf','done');",
        )
        .unwrap();
        FtsIndexer::upsert_for_edition_tx(&conn, 1).unwrap();
        FtsIndexer::upsert_for_edition_tx(&conn, 2).unwrap();
        conn
    }

    fn rows(conn: &Connection, sql: &str) -> Vec<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        let cols = stmt.column_count();
        let found = stmt
            .query_map([], |r| {
                Ok((0..cols)
                    .map(|i| match r.get_ref(i).unwrap() {
                        rusqlite::types::ValueRef::Null => "NULL".to_string(),
                        rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                        rusqlite::types::ValueRef::Real(f) => f.to_string(),
                        rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                        rusqlite::types::ValueRef::Blob(_) => "BLOB".to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("|"))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        found
    }

    /// Tudo que a mesclagem pode tocar, numa lista comparável.
    fn dump(conn: &Connection) -> Vec<Vec<String>> {
        [
            "SELECT id, work_id, title, publisher, pages, rating, cover_path, cover_url, read_status FROM edition ORDER BY id",
            "SELECT id, title, description FROM work ORDER BY id",
            "SELECT work_id, author_id FROM work_author ORDER BY 1,2",
            "SELECT series_id, work_id FROM series_entry ORDER BY 1,2",
            "SELECT id, edition_id FROM file ORDER BY id",
            "SELECT id, edition_id, number FROM reading ORDER BY id",
            "SELECT edition_id, tag_id FROM book_tag ORDER BY 1,2",
            "SELECT collection_id, edition_id FROM collection_item ORDER BY 1,2",
            "SELECT scheme, value, edition_id FROM identifier ORDER BY 1,2",
            "SELECT id, edition_id FROM provider_hit ORDER BY id",
            "SELECT source, edition_id FROM external_rating ORDER BY 1,2",
            "SELECT edition_id FROM identify_result ORDER BY 1",
            "SELECT edition_id FROM match_event ORDER BY 1",
            "SELECT id, edition_id FROM organize_op ORDER BY id",
            "SELECT rowid FROM search ORDER BY 1",
        ]
        .iter()
        .map(|sql| rows(conn, sql))
        .collect()
    }

    fn in_transaction<T>(conn: &Connection, work: impl FnOnce() -> Result<T, PortError>) -> Result<T, PortError> {
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let result = work();
        conn.execute_batch(if result.is_ok() { "COMMIT" } else { "ROLLBACK" }).unwrap();
        result
    }

    /// T6: a mesclagem completa confere cada item da P3.5; um erro no meio (trigger no DELETE de B) deixa A e B
    /// exatamente como estavam (P3.9).
    #[test]
    fn merge_moves_everything_in_one_transaction_and_a_forced_failure_changes_nothing() {
        let conn = two_editions();
        let before = dump(&conn);

        conn.execute_batch(
            "CREATE TRIGGER falha BEFORE DELETE ON edition WHEN OLD.id = 2
             BEGIN SELECT RAISE(ABORT, 'falha forçada'); END;",
        )
        .unwrap();
        assert!(in_transaction(&conn, || merge_editions_tx(&conn, 1, 2)).is_err());
        assert_eq!(dump(&conn), before, "a falha tem de desfazer a transação inteira");
        conn.execute_batch("DROP TRIGGER falha").unwrap();

        let summary = in_transaction(&conn, || merge_editions_tx(&conn, 1, 2)).unwrap();
        assert_eq!(summary, MergeSummary { files: 1, readings: 2, identifiers: 2, work_deleted: true });

        let d = dump(&conn);
        // Edição: A mantém título e páginas e ganha o que faltava (editora, nota, capa); B some; a obra de B também.
        assert_eq!(rows(&conn, "SELECT id FROM edition"), ["1"]);
        assert_eq!(
            rows(&conn, "SELECT publisher, pages, rating, cover_path, cover_url FROM edition WHERE id = 1"),
            ["Pub B|100|4.5|/dados/capas/e2-1/aaaaaaaaaaaaaaaa.png|https://x.test/c.png"]
        );
        assert_eq!(rows(&conn, "SELECT id FROM work"), ["1"]);
        assert_eq!(rows(&conn, "SELECT description FROM work WHERE id = 1"), ["Descrição B"]);
        // Autor e série: A não tinha, recebe os de B.
        assert_eq!(d[2], ["1|1"]);
        assert_eq!(d[3], ["1|1"]);
        // Arquivos de B passam para A.
        assert_eq!(d[4], ["1|1", "2|1"]);
        // Leituras: três, ids mantidos, numeradas 1..3 por data (B1 de 2023, A1 de 2024, B2 de 2025).
        assert_eq!(rows(&conn, "SELECT id, number FROM reading ORDER BY number"), ["20|1", "10|2", "21|3"]);
        // Status segue a leitura mais recente (RN-02).
        assert_eq!(
            crate::reading::status_for_edition_conn(&conn, 1).unwrap(),
            Some(mai_core::reading::ReadingStatus::Reading)
        );
        // Marcadores e coleções: união.
        assert_eq!(d[6], ["1|1", "1|2"]);
        assert_eq!(d[7], ["1|1"]);
        // Identificadores: todos em A.
        assert_eq!(d[8].len(), 3);
        assert!(d[8].iter().all(|row| row.ends_with("1")));
        // Provedores: o `google` de B passa para A; o `openlibrary` de B, que A já tinha, fica solto.
        assert_eq!(d[9], ["1|1", "2|NULL", "3|1"]);
        assert_eq!(d[10], ["gr|1", "ol|1"]);
        // A revisão de B se resolve; a de A fica.
        assert_eq!(d[11], ["1"]);
        assert_eq!(d[12], ["1"]);
        // O organizador: a operação de B passa para A em vez de ser apagada pelo CASCADE.
        assert_eq!(d[13], ["1|1"]);
        // Busca: A acha o autor, a série e o marcador que vieram de B; B saiu do índice.
        assert_eq!(d[14], ["1"]);
        for term in ["Autor", "Série", "y"] {
            assert_eq!(rows(&conn, &format!("SELECT rowid FROM search WHERE search MATCH '{term}'")), ["1"], "{term}");
        }
    }
}
