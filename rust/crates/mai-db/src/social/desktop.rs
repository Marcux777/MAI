//! RF-IMP-01. A importação do desktop só acrescenta edições.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
struct Catalog {
    ids: HashSet<String>,
    isbns: HashSet<String>,
    titles: HashSet<(String, String)>,
}

impl Catalog {
    fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let mut catalog = Self::default();
        let mut ids = conn.prepare(
            "SELECT scheme, value FROM identifier WHERE scheme IN ('GOODREADS','ISBN','ISBN10','ISBN13')",
        )?;
        let mut rows = ids.query([])?;
        while let Some(row) = rows.next()? {
            let value: String = row.get(1)?;
            if row.get::<_, String>(0)? == "GOODREADS" {
                catalog.ids.insert(value);
            } else if let Some(code) = mai_core::isbn::isbn13(&value) {
                catalog.isbns.insert(code);
            }
        }
        let mut titles = conn.prepare(
            "SELECT COALESCE(NULLIF(e.title,''),w.title), COALESCE(a.name,'')
             FROM edition e JOIN work w ON w.id=e.work_id
             LEFT JOIN work_author wa ON wa.work_id=w.id LEFT JOIN author a ON a.id=wa.author_id",
        )?;
        let mut rows = titles.query([])?;
        while let Some(row) = rows.next()? {
            let title = normalize(&row.get::<_, String>(0)?);
            let author = normalize(&row.get::<_, String>(1)?);
            catalog.titles.insert((title, author));
        }
        Ok(catalog)
    }
}

/// A mesma seleção é refeita na transação para proteger inclusões após a prévia.
pub fn goodreads_candidates(conn: &Connection, rows: &[GoodreadsRow]) -> Result<Vec<usize>, PortError> {
    let mut catalog = Catalog::load(conn).map_err(|e| PortError::Storage(e.to_string()))?;
    let mut selected = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let key = (normalize(&row.title), normalize(row.authors.first().map_or("Desconhecido", String::as_str)));
        if row.goodreads_id.as_ref().is_some_and(|id| catalog.ids.contains(id))
            || row.isbn13.as_ref().is_some_and(|isbn| catalog.isbns.contains(isbn))
            || catalog.titles.contains(&key)
        {
            continue;
        }
        catalog.titles.insert(key);
        catalog.ids.extend(row.goodreads_id.iter().cloned());
        catalog.isbns.extend(row.isbn13.iter().cloned());
        selected.push(index);
    }
    Ok(selected)
}

pub fn insert_goodreads_tx(conn: &Connection, rows: &[GoodreadsRow]) -> Result<usize, PortError> {
    let selected = goodreads_candidates(conn, rows)?;
    let opts = GoodreadsSyncOptions {
        apply_tags: false,
        apply_read_status: false,
        ..Default::default()
    };
    let mut result = GoodreadsSyncResult::default();
    for &index in &selected {
        let row = &rows[index];
        let status = row.desktop_status().ok_or_else(|| PortError::InvalidInput("Estante desconhecida".into()))?;
        let id = create_edition_from_row(conn, row, &opts, &mut result)?;
        crate::reading::set_catalog_status_tx(conn, id, status)?;
        FtsIndexer::upsert_for_edition_tx(conn, id)?;
    }
    Ok(selected.len())
}
