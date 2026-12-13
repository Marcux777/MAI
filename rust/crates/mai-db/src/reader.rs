use crate::fulltext::Source;
use mai_core::ports::PortError;
use rusqlite::{params, Connection, OptionalExtension};
fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

pub fn source(c: &Connection, edition: i64, id: i64) -> Result<Source, PortError> {
    c.query_row("SELECT path,lower(ext),sha256 FROM file WHERE id=?1 AND edition_id=?2 AND edition_id NOT IN (SELECT edition_id FROM trash) AND coalesce(drm,0)=0 AND length(sha256)=64",params![id,edition],|r|Ok(Source{id,edition,path:r.get(0)?,ext:r.get(1)?,sha:r.get(2)?,drm:false,stamp:None,units:0,blank:0})).optional().map_err(storage)?.ok_or(PortError::NotFound("anexo".into()))
}

pub fn position(c: &Connection, id: i64) -> Result<u32, PortError> {
    Ok(c.query_row(
        "SELECT position FROM reader_state WHERE file_id=?1",
        [id],
        |r| r.get(0),
    )
    .optional()
    .map_err(storage)?
    .unwrap_or(1))
}

pub fn visit(
    c: &Connection,
    s: &Source,
    unit: u32,
    mark: Option<bool>,
) -> Result<Vec<u32>, PortError> {
    let live = source(c, s.edition, s.id)?;
    if live.sha != s.sha || live.ext != s.ext || live.path != s.path {
        return Err(PortError::Conflict("Anexo alterado".into()));
    }
    c.execute("INSERT INTO reader_state(file_id,position) VALUES(?1,?2) ON CONFLICT(file_id) DO UPDATE SET position=excluded.position WHERE position<>excluded.position",params![s.id,unit]).map_err(storage)?;
    if let Some(add) = mark {
        c.execute(
            if add {
                "INSERT OR IGNORE INTO reader_mark(file_id,unit) VALUES(?1,?2)"
            } else {
                "DELETE FROM reader_mark WHERE file_id=?1 AND unit=?2"
            },
            params![s.id, unit],
        )
        .map_err(storage)?;
    }
    let mut q = c
        .prepare("SELECT unit FROM reader_mark WHERE file_id=?1 ORDER BY unit")
        .map_err(storage)?;
    let rows = q.query_map([s.id], |r| r.get(0)).map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}
