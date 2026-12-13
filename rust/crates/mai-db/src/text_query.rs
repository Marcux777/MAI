//! Busca literal no índice local de anexos.
use crate::fulltext::Source;
use mai_core::ports::PortError;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Filters {
    pub query: String,
    pub title: String,
    pub author: String,
    pub year: Option<u16>,
    pub kind: String,
    pub collection_id: Option<i64>,
    pub unit: Option<u32>,
    pub page_order: bool,
}
#[derive(Debug, Serialize)]
pub struct Hit {
    pub edition_id: i64,
    pub file_id: i64,
    pub title: String,
    pub format: String,
    pub unit: u32,
    pub excerpt: String,
}
fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

pub struct Matches {
    pub total: usize,
    pub sources: Vec<Source>,
    pub hits: Vec<Hit>,
}
pub fn search(c: &Connection, q: &Filters, offset: usize) -> Result<Matches, PortError> {
    let phrase = format!("\"{}\"", q.query.trim().replace('"', "\"\""));
    let args = params![
        phrase,
        q.title.trim(),
        q.author.trim(),
        q.year,
        q.kind,
        q.collection_id,
        q.unit
    ];
    let from="FROM page_fts JOIN file f ON f.id=page_fts.file_id JOIN text_index i ON i.file_id=f.id
 JOIN active_edition e ON e.id=f.edition_id JOIN work w ON w.id=e.work_id
 WHERE page_fts MATCH ?1 AND instr(lower(coalesce(e.title,w.title)),lower(?2))>0
 AND (?3='' OR EXISTS(SELECT 1 FROM work_author wa JOIN author a ON a.id=wa.author_id
 WHERE wa.work_id=w.id AND wa.role='author' AND instr(lower(a.name),lower(?3))>0))
 AND (?4 IS NULL OR e.pub_year=?4) AND (?5='' OR e.item_type=?5)
 AND (?6 IS NULL OR EXISTS(SELECT 1 FROM collection_item ci WHERE ci.edition_id=e.id AND ci.collection_id=?6))
 AND (?7 IS NULL OR page_fts.unit=?7)";
    let order = if q.page_order {
        "unit,f.id"
    } else {
        "page_fts.rank,f.id,unit"
    };
    let tx = c.unchecked_transaction().map_err(storage)?;
    let mut total = 0;
    let sources = tx.prepare(&format!("SELECT f.id,e.id,f.path,lower(f.ext),f.sha256,coalesce(f.drm,0),i.stamp,i.units,i.blank,count(*) {from} GROUP BY f.id")).map_err(storage)?
        .query_map(args, |r| {
            let source = Source {
                id: r.get(0)?,
                edition: r.get(1)?,
                path: r.get(2)?,
                ext: r.get(3)?,
                sha: r.get(4)?,
                drm: r.get(5)?,
                stamp: r.get(6)?,
                units: r.get(7)?,
                blank: r.get(8)?,
            };
            total += r.get::<_, usize>(9)?;
            Ok(source)
        }).map_err(storage)?.collect::<Result<Vec<_>, _>>().map_err(storage)?;
    let sql = format!(
        "SELECT f.id,e.id,lower(f.ext),
 substr(coalesce(e.title,w.title),1,300),unit,substr(snippet(page_fts,0,'','','…',24),1,400) {from}
 ORDER BY {order} LIMIT 20 OFFSET {offset}"
    );
    let hits = tx
        .prepare(&sql)
        .map_err(storage)?
        .query_map(args, |r| {
            Ok(Hit {
                edition_id: r.get(1)?,
                file_id: r.get(0)?,
                format: r.get(2)?,
                title: r.get(3)?,
                unit: r.get(4)?,
                excerpt: r.get(5)?,
            })
        })
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(Matches {
        total,
        sources,
        hits,
    })
}
pub fn save(c: &Connection, name: &str, filters: &str) -> Result<bool, PortError> {
    c.execute(
        "INSERT INTO saved_query(name,filters) VALUES(?1,?2) ON CONFLICT(name) DO NOTHING",
        params![name, filters],
    )
    .map(|n| n == 1)
    .map_err(storage)
}
pub fn remove(c: &Connection, name: &str) -> Result<(), PortError> {
    c.execute("DELETE FROM saved_query WHERE name=?1", [name])
        .map_err(storage)?;
    Ok(())
}
pub fn list(c: &Connection) -> Result<Vec<(String, String)>, PortError> {
    let mut stmt = c
        .prepare("SELECT name,filters FROM saved_query ORDER BY name COLLATE NOCASE")
        .map_err(storage)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}
pub fn current(c: &Connection, rows: &[Source]) -> Result<bool, PortError> {
    let expected =
        serde_json::to_string(&rows.iter().map(|s| (s.id, &s.stamp)).collect::<Vec<_>>())
            .map_err(|e| PortError::Storage(e.to_string()))?;
    c.query_row("SELECT NOT EXISTS(SELECT 1 FROM json_each(?1) j LEFT JOIN text_index i ON i.file_id=json_extract(j.value,'$[0]') WHERE i.stamp IS NOT json_extract(j.value,'$[1]'))",[expected],|r|r.get(0)).map_err(storage)
}
