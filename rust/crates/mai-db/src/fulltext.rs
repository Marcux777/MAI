//! Índice local separado da busca bibliográfica.
use mai_core::ports::PortError;
use rusqlite::{params, Connection};

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

#[derive(Debug, Clone)]
pub struct Source {
    pub id: i64,
    pub edition: i64,
    pub path: String,
    pub ext: String,
    pub sha: String,
    pub drm: bool,
    pub stamp: Option<String>,
    pub units: usize,
    pub blank: usize,
}
pub fn sources(c: &Connection) -> Result<Vec<Source>, PortError> {
    let mut query=c.prepare("SELECT f.id,f.edition_id,f.path,lower(coalesce(f.ext,'')),coalesce(f.sha256,''),coalesce(f.drm,0),i.stamp,coalesce(i.units,0),coalesce(i.blank,0)
       FROM file f LEFT JOIN text_index i ON i.file_id=f.id WHERE f.edition_id IS NOT NULL AND f.edition_id NOT IN (SELECT edition_id FROM trash) ORDER BY f.id").map_err(storage)?;
    let rows = query
        .query_map([], |r| {
            Ok(Source {
                id: r.get(0)?,
                edition: r.get(1)?,
                path: r.get(2)?,
                ext: r.get(3)?,
                sha: r.get(4)?,
                drm: r.get(5)?,
                stamp: r.get(6)?,
                units: r.get(7)?,
                blank: r.get(8)?,
            })
        })
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}
pub fn forget(c: &Connection, id: i64, stamp: &str) -> Result<(), PortError> {
    c.execute(
        "DELETE FROM text_index WHERE file_id=?1 AND stamp=?2",
        params![id, stamp],
    )
    .map_err(storage)?;
    Ok(())
}
/// A limpeza alcança também arquivos de edições na lixeira, ausentes de `sources`.
pub fn has_index(c: &Connection) -> Result<bool, PortError> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM text_index)", [], |r| r.get(0))
        .map_err(storage)
}
pub fn clear(c: &Connection) -> Result<(), PortError> {
    c.execute("DELETE FROM text_index", []).map_err(storage)?;
    Ok(())
}
pub fn store(c: &Connection, s: &Source, stamp: &str, pages: &[String]) -> Result<(), PortError> {
    let blank = pages.iter().filter(|v| v.trim().is_empty()).count();
    let first: i64 = c
        .query_row("SELECT coalesce(max(rowid),0)+1 FROM page_fts", [], |r| {
            r.get(0)
        })
        .map_err(storage)?;
    let inserted=c.execute("INSERT INTO text_index(file_id,stamp,units,blank,first_page)
        SELECT id,?1,?2,?3,?9 FROM file WHERE id=?4 AND edition_id=?5 AND sha256=?6 AND path=?7 AND lower(ext)=?8 AND coalesce(drm,0)=0",
        params![stamp,pages.len(),blank,s.id,s.edition,s.sha,s.path,s.ext,first]).map_err(storage)?;
    if inserted != 1 {
        return Err(PortError::Conflict("anexo alterado".into()));
    }
    let mut insert = c
        .prepare("INSERT INTO page_fts(body,file_id,unit,rowid) VALUES(?1,?2,?3,?4)")
        .map_err(storage)?;
    for (i, page) in pages.iter().enumerate() {
        insert
            .execute(params![page, s.id, i + 1, first + i as i64])
            .map_err(storage)?;
    }
    Ok(())
}
