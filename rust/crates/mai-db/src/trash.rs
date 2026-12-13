use mai_core::ports::PortError;
use rusqlite::{params, Connection};
fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}
#[derive(Clone, Debug)]
pub struct Removed {
    pub id: i64,
    pub title: String,
    pub removed_at: String,
    pub ticket: String,
}
pub fn list(c: &Connection) -> Result<Vec<Removed>, PortError> {
    let mut q=c.prepare("SELECT e.id,coalesce(e.title,w.title),t.removed_at,t.ticket FROM trash t JOIN edition e ON e.id=t.edition_id JOIN work w ON w.id=e.work_id ORDER BY t.removed_at DESC,e.id").map_err(storage)?;
    let rows = q
        .query_map([], |r| {
            Ok(Removed {
                id: r.get(0)?,
                title: r.get(1)?,
                removed_at: r.get(2)?,
                ticket: r.get(3)?,
            })
        })
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}
pub fn active(c: &Connection, id: i64) -> Result<bool, PortError> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM active_edition WHERE id=?1)",
        [id],
        |r| r.get(0),
    )
    .map_err(storage)
}
fn available(c: &Connection, id: i64) -> Result<(), PortError> {
    let busy:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM organize_op o JOIN organize_manifest m ON m.id=o.manifest_id WHERE o.edition_id=?1 AND (o.status IN ('moving','rolling_back') OR m.status IN ('applying','rolling_back')))",[id],|r|r.get(0)).map_err(storage)?;
    if busy {
        return Err(PortError::Conflict("organização".into()));
    }
    Ok(())
}
pub fn discard(c: &Connection, id: i64, ticket: &str) -> Result<(), PortError> {
    available(c, id)?;
    if c.execute(
        "INSERT INTO trash(edition_id,ticket) SELECT id,?2 FROM active_edition WHERE id=?1",
        params![id, ticket],
    )
    .map_err(storage)?
        != 1
    {
        return Err(PortError::NotFound("edição".into()));
    }
    Ok(())
}
pub fn resolve(c: &Connection, item: &Removed, purge: bool) -> Result<(), PortError> {
    available(c, item.id)?;
    if c.execute(
        "DELETE FROM trash WHERE edition_id=?1 AND ticket=?2",
        params![item.id, item.ticket],
    )
    .map_err(storage)?
        != 1
    {
        return Err(PortError::NotFound("entrada antiga".into()));
    }
    if purge {
        let (count, _) = crate::books::delete_editions_tx(c, &[item.id])?;
        if count != 1 {
            return Err(PortError::NotFound("edição".into()));
        }
    }
    Ok(())
}
