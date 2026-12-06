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
    let mut joins = String::from("FROM edition e JOIN work w ON w.id = e.work_id");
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
             FROM edition e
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
                "SELECT id, path, ext, size_bytes, sha256, mime, COALESCE(drm, 0), added_at, last_seen
                 FROM file WHERE edition_id = ?1 ORDER BY id ASC",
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
            .prepare("SELECT path FROM file WHERE edition_id = ?1")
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
         WHERE auto_accepted = 0 AND top_score >= ?1 AND top_score {cmp_op} ?2"
    );
    let total: i64 = conn
        .query_row(&count_sql, params![min_score, max_score], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let list_sql = format!(
        "SELECT ir.edition_id, COALESCE(w.title, e.title, ''), e.title,
                CAST(ROUND(ir.top_score * 1000.0) AS INTEGER), ir.candidates_json
         FROM identify_result ir
         JOIN edition e ON e.id = ir.edition_id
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
