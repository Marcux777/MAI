//! Relação dirigida pela edição de origem da anotação.
use mai_core::ports::PortError;
use rusqlite::{params, Connection};
use serde::Serialize;
fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}
#[derive(Serialize, Debug, Clone)]
pub struct Edge {
    pub source: i64,
    pub target: i64,
    pub kind: String,
    pub origin: String,
    pub title: String,
    pub note_id: String,
    pub unit: u32,
    pub quote: String,
    pub field: String,
    pub analyst: String,
    pub creator: String,
}
pub fn link(
    c: &Connection,
    source: i64,
    target: i64,
    note: &str,
    kind: &str,
    origin: &str,
) -> Result<bool, PortError> {
    c.execute("INSERT OR IGNORE INTO citation_edge(note_id,target,kind,origin)
 SELECT a.id,?2,?4,?5 FROM annotation a JOIN active_edition e ON e.id=a.edition_id JOIN active_edition t ON t.id=?2
 WHERE a.edition_id=?1 AND a.id=?3 AND e.id<>t.id",params![source,target,note,kind,origin]).map(|n|n==1).map_err(storage)
}
pub const RELATIONS_PAGE: usize = 20;

pub fn edges(c: &Connection, id: i64, offset: usize) -> Result<Vec<Edge>, PortError> {
    read_edges(c, id, offset, RELATIONS_PAGE)
}

pub fn edge_page(c: &Connection, id: i64, offset: usize) -> Result<(Vec<Edge>, bool), PortError> {
    let mut rows = read_edges(c, id, offset, RELATIONS_PAGE + 1)?;
    let more = rows.len() > RELATIONS_PAGE;
    rows.truncate(RELATIONS_PAGE);
    Ok((rows, more))
}

fn read_edges(c: &Connection, id: i64, offset: usize, limit: usize) -> Result<Vec<Edge>, PortError> {
    let mut q=c.prepare("SELECT a.edition_id,r.target,r.kind,r.origin,substr(coalesce(e.title,w.title),1,300),a.id,a.unit,a.quote,a.field,a.analyst,a.creator
 FROM citation_edge r JOIN annotation a ON a.id=r.note_id
 JOIN active_edition e ON e.id=CASE WHEN a.edition_id=?1 THEN r.target ELSE a.edition_id END
 JOIN work w ON w.id=e.work_id
 WHERE (a.edition_id=?1 OR r.target=?1) AND EXISTS(SELECT 1 FROM active_edition WHERE id=?1)
 ORDER BY a.edition_id,r.target,r.kind,r.note_id LIMIT ?3 OFFSET ?2").map_err(storage)?;
    let rows = q
        .query_map(params![id, offset, limit], |r| {
            Ok(Edge {
                source: r.get(0)?,
                target: r.get(1)?,
                kind: r.get(2)?,
                origin: r.get(3)?,
                title: r.get(4)?,
                note_id: r.get(5)?,
                unit: r.get(6)?,
                quote: r.get(7)?,
                field: r.get(8)?,
                analyst: r.get(9)?,
                creator: r.get(10)?,
            })
        })
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}
pub fn merge(c: &Connection, keep: i64, drop: i64) -> Result<(), PortError> {
    c.execute("DELETE FROM citation_edge WHERE target IN (?1,?2) AND note_id IN (SELECT id FROM annotation WHERE edition_id IN (?1,?2))",params![keep,drop]).map_err(storage)?;
    c.execute("INSERT OR IGNORE INTO citation_edge SELECT note_id,?1,kind,origin FROM citation_edge WHERE target=?2",params![keep,drop]).map_err(storage)?;
    c.execute("DELETE FROM citation_edge WHERE target=?1", [drop])
        .map_err(storage)?;
    Ok(())
}

pub fn corpus(c: &Connection) -> Result<Vec<mai_core::similarity::Record>, PortError> {
    use mai_core::similarity::{Record, MAX_DOCS};
    let mut q = c
        .prepare(
            "SELECT e.id,substr(coalesce(e.title,w.title),1,300),
    substr(CAST(coalesce(json_extract(e.csl_json,'$.keyword'),'') AS TEXT),1,512),
    substr(CAST(coalesce(json_extract(e.csl_json,'$.abstract'),'') AS TEXT),1,2048)
    FROM active_edition e JOIN work w ON w.id=e.work_id ORDER BY e.id LIMIT ?1",
        )
        .map_err(storage)?;
    let rows = q
        .query_map([MAX_DOCS + 1], |r| {
            Ok(Record {
                id: r.get(0)?,
                title: r.get(1)?,
                keywords: r.get(2)?,
                summary: r.get(3)?,
            })
        })
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}
