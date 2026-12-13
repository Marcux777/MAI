use crate::fulltext::Source;
use mai_core::ports::PortError;
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Annotation {
    pub id: String,
    pub edition_id: i64,
    pub title: String,
    pub file_id: i64,
    pub unit: u32,
    pub start_byte: usize,
    pub quote: String,
    pub color: String,
    pub field: String,
    pub comment: String,
    pub creator: String,
    pub analyst: String,
    pub revision: i64,
    #[serde(rename = "catalog_linked")]
    pub linked: bool,
    #[serde(skip)]
    pub sha: String,
}
fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}
pub fn add(c: &Connection, s: &Source, a: &Annotation) -> Result<(), PortError> {
    let live = crate::reader::source(c, s.edition, s.id)?;
    if live.sha != s.sha || live.path != s.path || live.ext != s.ext {
        return Err(PortError::NotFound("anexo".into()));
    }
    let n=c.execute("INSERT INTO annotation(id,edition_id,file_id,sha,unit,start_byte,quote,color,field,comment,creator,analyst)
 SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11 WHERE NOT EXISTS(
 SELECT 1 FROM annotation WHERE edition_id=?2 AND file_id=?3 AND sha=?4 AND unit=?5 AND field=?9
 AND start_byte<?6+length(CAST(?7 AS BLOB)) AND start_byte+length(CAST(quote AS BLOB))>?6)",
 params![a.id,s.edition,s.id,s.sha,a.unit,a.start_byte,a.quote,a.color,a.field,a.comment,a.creator]).map_err(storage)?;
    if n != 1 {
        return Err(PortError::Conflict("sobreposição".into()));
    }
    Ok(())
}
pub fn revise(
    c: &Connection,
    a: &Annotation,
    change: Option<(&str, &str)>,
) -> Result<bool, PortError> {
    let n=match change{
 Some((color,comment))=>c.execute("UPDATE annotation SET revision=revision+1,color=?4,comment=?5,analyst=CASE WHEN comment=?5 THEN analyst ELSE 'user' END WHERE id=?1 AND edition_id=?2 AND revision=?3",params![a.id,a.edition_id,a.revision,color,comment]),
 None=>c.execute("DELETE FROM annotation WHERE id=?1 AND edition_id=?2 AND revision=?3",params![a.id,a.edition_id,a.revision])
 }.map_err(storage)?;
    Ok(n == 1)
}
pub const EVIDENCE_PAGE: usize = 20;

pub fn list(
    c: &Connection,
    ids: &[i64],
    term: &str,
    offset: usize,
    page: Option<(i64, u32)>,
) -> Result<Vec<Annotation>, PortError> {
    let limit = if page.is_some() { 501 } else { EVIDENCE_PAGE };
    read(c, ids, term, offset, page, limit)
}

/// A linha adicional só informa se cabe oferecer a próxima página da matriz.
pub fn evidence_page(
    c: &Connection, ids: &[i64], term: &str, offset: usize,
) -> Result<(Vec<Annotation>, bool), PortError> {
    let mut rows = read(c, ids, term, offset, None, EVIDENCE_PAGE + 1)?;
    let more = rows.len() > EVIDENCE_PAGE;
    rows.truncate(EVIDENCE_PAGE);
    Ok((rows, more))
}

fn read(
    c: &Connection,
    ids: &[i64],
    term: &str,
    offset: usize,
    page: Option<(i64, u32)>,
    limit: usize,
) -> Result<Vec<Annotation>, PortError> {
    let editions = serde_json::to_string(ids).map_err(|e| PortError::Storage(e.to_string()))?;
    let mut q=c.prepare("SELECT a.id,a.edition_id,substr(coalesce(e.title,w.title),1,300),a.file_id,a.unit,a.start_byte,a.quote,a.color,a.field,a.comment,a.creator,a.analyst,a.revision,f.id IS NOT NULL,a.sha
 FROM annotation a JOIN active_edition e ON e.id=a.edition_id JOIN work w ON w.id=e.work_id
 LEFT JOIN file f ON f.id=a.file_id AND f.sha256=a.sha AND f.edition_id=e.id AND coalesce(f.drm,0)=0
 WHERE a.edition_id IN(SELECT value FROM json_each(?1))
 AND (?2='' OR instr(lower(a.quote),lower(?2)) OR instr(lower(a.comment),lower(?2)) OR instr(lower(a.field),lower(?2)))
 AND (?3 IS NULL OR (f.id=?3 AND a.unit=?4))
 ORDER BY a.edition_id,a.file_id,a.unit,a.start_byte,a.id LIMIT ?5 OFFSET ?6").map_err(storage)?;
    let rows = q
        .query_map(
            params![
                editions,
                term,
                page.map(|p| p.0),
                page.map(|p| p.1),
                limit,
                offset
            ],
            |r| {
                Ok(Annotation {
                    id: r.get(0)?,
                    edition_id: r.get(1)?,
                    title: r.get(2)?,
                    file_id: r.get(3)?,
                    unit: r.get(4)?,
                    start_byte: r.get(5)?,
                    quote: r.get(6)?,
                    color: r.get(7)?,
                    field: r.get(8)?,
                    comment: r.get(9)?,
                    creator: r.get(10)?,
                    analyst: r.get(11)?,
                    revision: r.get(12)?,
                    linked: r.get(13)?,
                    sha: r.get(14)?,
                })
            },
        )
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}

pub fn indexed(
    c: &Connection,
    edition: i64,
    file: i64,
    unit: u32,
) -> Result<(String, String), PortError> {
    c.query_row("SELECT i.stamp,p.body FROM text_index i JOIN file f ON f.id=i.file_id JOIN page_fts p ON p.rowid=i.first_page+?3-1 AND p.file_id=f.id AND p.unit=?3 WHERE f.edition_id=?1 AND f.id=?2",params![edition,file,unit],|r|Ok((r.get(0)?,r.get(1)?))).map_err(storage)
}
