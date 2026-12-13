use std::collections::{BTreeSet, HashMap};

use mai_core::domain::{CountStat, LibraryStats, YearStat};
use mai_core::ports::PortError;
use rusqlite::{params, Connection, OptionalExtension};

pub fn get_library_stats_conn(
    conn: &Connection,
    pages_per_hour: f64,
) -> Result<LibraryStats, PortError> {
    let work_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM work WHERE id NOT IN (SELECT work_id FROM edition JOIN trash ON trash.edition_id=edition.id EXCEPT SELECT work_id FROM active_edition)", [], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let edition_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM active_edition", [], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let file_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM file WHERE edition_id IS NULL OR edition_id NOT IN (SELECT edition_id FROM trash)", [], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let author_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM author", [], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let format_count: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT UPPER(format)) FROM active_edition WHERE format IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let read_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM active_edition WHERE read_status = 'read'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let unread_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM active_edition WHERE read_status != 'read' OR read_status IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let (total_pages, pages_with_count, max_pages): (i64, i64, Option<i32>) = conn
        .query_row(
            "SELECT COALESCE(SUM(pages), 0), COUNT(*), MAX(pages)
             FROM active_edition WHERE pages IS NOT NULL AND pages > 0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let avg_pages = if pages_with_count > 0 {
        Some(total_pages as f64 / pages_with_count as f64)
    } else {
        None
    };

    let max_pages_title: Option<String> = if let Some(mp) = max_pages {
        conn.query_row(
            "SELECT COALESCE(NULLIF(e.title,''), w.title)
             FROM active_edition e LEFT JOIN work w ON w.id = e.work_id
             WHERE e.pages = ?1 LIMIT 1",
            params![mp],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?
        .flatten()
    } else {
        None
    };

    let reading_hours = if pages_per_hour > 0.0 && total_pages > 0 {
        Some(total_pages as f64 / pages_per_hour)
    } else {
        None
    };

    let (total_file_bytes, files_with_size): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(size_bytes), 0), COUNT(*)
             FROM file WHERE (edition_id IS NULL OR edition_id NOT IN (SELECT edition_id FROM trash)) AND size_bytes IS NOT NULL AND size_bytes > 0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let avg_file_bytes = if files_with_size > 0 {
        Some(total_file_bytes as f64 / files_with_size as f64)
    } else {
        None
    };

    let (year_min, year_max): (Option<i32>, Option<i32>) = conn
        .query_row(
            "SELECT MIN(pub_year), MAX(pub_year) FROM active_edition WHERE pub_year IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let missing_year_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM active_edition WHERE pub_year IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let top_authors = query_count_stats(
        conn,
        "SELECT a.name, COUNT(DISTINCT e.id) AS cnt
         FROM author a
         JOIN work_author wa ON wa.author_id = a.id
         JOIN work w ON w.id = wa.work_id
         JOIN active_edition e ON e.work_id = w.id
         GROUP BY a.id
         ORDER BY cnt DESC, a.name ASC
         LIMIT 5",
    )?;

    let top_series = query_count_stats(
        conn,
        "SELECT s.name, COUNT(DISTINCT e.id) AS cnt
         FROM series s
         JOIN series_entry se ON se.series_id = s.id
         JOIN work w ON w.id = se.work_id
         JOIN active_edition e ON e.work_id = w.id
         GROUP BY s.id
         ORDER BY cnt DESC, s.name ASC
         LIMIT 5",
    )?;

    let tag_counts = query_count_stats(
        conn,
        "SELECT t.name, COUNT(bt.edition_id) AS cnt
         FROM tag t
         JOIN book_tag bt ON bt.tag_id = t.id JOIN active_edition e ON e.id=bt.edition_id
         GROUP BY t.id
         ORDER BY cnt DESC, t.name ASC",
    )?;

    let format_counts = query_count_stats(
        conn,
        "SELECT COALESCE(NULLIF(UPPER(format), ''), 'Sem formato') AS fmt, COUNT(id) AS cnt
         FROM active_edition
         GROUP BY NULLIF(UPPER(format), '')
         ORDER BY cnt DESC",
    )?;

    let year_counts = {
        let mut stmt = conn
            .prepare(
                "SELECT pub_year, COUNT(id) FROM active_edition
                 WHERE pub_year IS NOT NULL
                 GROUP BY pub_year
                 ORDER BY pub_year ASC",
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        let res = stmt
            .query_map([], |r| {
                Ok(YearStat {
                    year: r.get(0)?,
                    count: r.get(1)?,
                })
            })
            .map_err(|e| PortError::Storage(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(e.to_string()))?;
        res
    };

    let (series_without_gaps, series_with_gaps, series_unknown) = compute_series_gaps(conn)?;

    Ok(LibraryStats {
        work_count,
        edition_count,
        file_count,
        author_count,
        format_count,
        read_count,
        unread_count,
        total_pages,
        pages_with_count,
        avg_pages,
        max_pages,
        max_pages_title,
        reading_hours,
        pages_per_hour,
        total_file_bytes,
        avg_file_bytes,
        year_min,
        year_max,
        top_authors,
        top_series,
        series_without_gaps,
        series_with_gaps,
        series_unknown,
        tag_counts,
        format_counts,
        year_counts,
        missing_year_count,
    })
}

fn query_count_stats(conn: &Connection, sql: &str) -> Result<Vec<CountStat>, PortError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let res = stmt
        .query_map([], |r| {
            Ok(CountStat {
                label: r.get(0)?,
                count: r.get(1)?,
            })
        })
        .map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(e.to_string()))?;
    Ok(res)
}

fn compute_series_gaps(conn: &Connection) -> Result<(i64, i64, i64), PortError> {
    let mut stmt = conn
        .prepare(
            "SELECT s.name, se.position
             FROM series s
             JOIN series_entry se ON se.series_id = s.id WHERE EXISTS(SELECT 1 FROM active_edition e WHERE e.work_id=se.work_id)",
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?)))
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let mut by_series: HashMap<String, Vec<Option<f64>>> = HashMap::new();
    for item in rows {
        let (name, pos) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        by_series.entry(name).or_default().push(pos);
    }

    let mut without_gaps = 0i64;
    let mut with_gaps = 0i64;
    let mut unknown = 0i64;

    for positions in by_series.values() {
        if positions.is_empty() || positions.iter().any(|p| p.is_none()) {
            unknown += 1;
            continue;
        }
        let mut ints = BTreeSet::new();
        let mut all_int = true;
        for pos in positions.iter().flatten() {
            if pos.fract() != 0.0 {
                all_int = false;
                break;
            }
            ints.insert(*pos as i64);
        }
        if !all_int || ints.is_empty() {
            unknown += 1;
            continue;
        }
        let first = *ints.iter().next().unwrap();
        let last = *ints.iter().next_back().unwrap();
        let expected = (last - first + 1) as usize;
        if expected == ints.len() {
            without_gaps += 1;
        } else {
            with_gaps += 1;
        }
    }

    Ok((without_gaps, with_gaps, unknown))
}
