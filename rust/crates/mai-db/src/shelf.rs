//! Consultas de leitura que a interface desktop precisa além de `BookRow`.

use mai_core::ports::PortError;
use rusqlite::{params, Connection};

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

/// `(edição, nota, caminho local da capa)`.
pub type ShelfExtra = (i64, Option<f64>, Option<String>);

/// Nota e capa de todas as edições.
pub fn shelf_extras_conn(conn: &Connection) -> Result<Vec<ShelfExtra>, PortError> {
    let mut stmt = conn
        .prepare("WITH ranked AS (
            SELECT e.work_id, rr.rating, ROW_NUMBER() OVER (
                PARTITION BY e.work_id
                ORDER BY COALESCE(r.finished_on, r.started_on, date(r.created_at)) DESC, r.id DESC
            ) AS pos
            FROM reading_rating rr JOIN reading r ON r.id=rr.reading_id
            JOIN edition e ON e.id=r.edition_id
        )
        SELECT e.id, COALESCE(ranked.rating, e.rating), NULLIF(e.cover_path, '')
        FROM edition e LEFT JOIN ranked ON ranked.work_id=e.work_id AND ranked.pos=1")
        .map_err(storage)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

/// Pares `(coleção, edição)`.
pub fn collection_pairs_conn(conn: &Connection) -> Result<Vec<(i64, i64)>, PortError> {
    let mut stmt = conn
        .prepare("SELECT collection_id, edition_id FROM collection_item WHERE edition_id NOT IN (SELECT edition_id FROM trash) ORDER BY collection_id, edition_id")
        .map_err(storage)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

/// Edições com um identificador ISBN igual a `digits` (só dígitos e `X`; hífens do banco ignorados).
pub fn edition_ids_by_isbn_conn(conn: &Connection, digits: &str) -> Result<Vec<i64>, PortError> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT edition_id FROM identifier
             WHERE edition_id NOT IN (SELECT edition_id FROM trash) AND UPPER(scheme) IN ('ISBN10', 'ISBN13', 'ISBN')
               AND UPPER(REPLACE(REPLACE(value, '-', ''), ' ', '')) = UPPER(?1)",
        )
        .map_err(storage)?;
    let rows = stmt
        .query_map(params![digits], |r| r.get(0))
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

/// Edições com o DOI `doi` (já normalizado, em minúsculas; DOI não diferencia maiúsculas).
pub fn edition_ids_by_doi_conn(conn: &Connection, doi: &str) -> Result<Vec<i64>, PortError> {
    let mut stmt = conn
        .prepare("SELECT DISTINCT edition_id FROM identifier WHERE UPPER(scheme) = 'DOI' AND LOWER(value) = ?1")
        .map_err(storage)?;
    let rows = stmt
        .query_map(params![doi], |r| r.get(0))
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}
