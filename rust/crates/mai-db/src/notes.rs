//! Notas privadas ficam fora da projeção bibliográfica e da busca de metadados.
use mai_core::ports::PortError;
use rusqlite::{params, Connection};

fn storage(e: rusqlite::Error) -> PortError {
    PortError::Storage(e.to_string())
}

pub fn add_tx(c: &Connection, edition: i64, body: &str, origin: &str) -> Result<i64, PortError> {
    if body.trim().is_empty() || body.len() > 65536 || body.contains('\0') {
        return Err(PortError::InvalidInput(
            "Nota vazia, inválida ou acima de 64 KiB.".into(),
        ));
    }
    c.execute(
        "INSERT INTO reference_note(edition_id,body,origin) VALUES(?1,?2,?3)",
        params![edition, body, origin],
    )
    .map_err(storage)?;
    Ok(c.last_insert_rowid())
}

pub fn bodies(c: &Connection, edition: i64) -> Result<Vec<(String, String)>, PortError> {
    let mut query = c
        .prepare("SELECT body,origin FROM reference_note WHERE edition_id=?1 ORDER BY id")
        .map_err(storage)?;
    let rows = query
        .query_map([edition], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}

pub fn restore_tx(
    c: &Connection,
    id: i64,
    notes: &[(String, String)],
    paths: &[Vec<String>],
) -> Result<(), PortError> {
    for (body, origin) in notes {
        add_tx(c, id, body, origin)?;
    }
    for path in paths {
        let mut parent = None;
        for name in path {
            use rusqlite::OptionalExtension;
            let found = c
                .query_row(
                    "SELECT id FROM collection WHERE parent_id IS ?1 AND name=?2",
                    params![parent, name],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)?;
            parent = Some(match found {
                Some(existing) => existing,
                None => crate::collections::create_collection_tx(c, name, parent)?.id,
            });
        }
        if let Some(shelf) = parent {
            crate::collections::add_collection_items_tx(c, shelf, &[id])?;
        }
    }
    Ok(())
}

pub fn paths(
    c: &Connection,
    ids: &[i64],
) -> Result<std::collections::HashMap<i64, Vec<Vec<String>>>, PortError> {
    let wanted: std::collections::HashSet<_> = ids.iter().copied().collect();
    let rows = crate::collections::list_collections_conn(c)?.items;
    let by_id: std::collections::HashMap<_, _> = rows.iter().map(|r| (r.id, r)).collect();
    let mut result = std::collections::HashMap::new();
    for (shelf, edition) in crate::shelf::collection_pairs_conn(c)? {
        if !wanted.contains(&edition) {
            continue;
        }
        let mut current = Some(shelf);
        let mut path = vec![];
        while let Some(id) = current {
            if path.len() >= 32 {
                return Err(PortError::InvalidInput(
                    "Ciclo ou estante muito profunda.".into(),
                ));
            }
            let row = by_id
                .get(&id)
                .ok_or(PortError::NotFound("estante".into()))?;
            path.push(row.name.clone());
            current = row.parent_id;
        }
        path.reverse();
        result.entry(edition).or_insert_with(Vec::new).push(path);
    }
    Ok(result)
}

#[derive(Clone, Debug)]
pub struct Note {
    pub id: i64,
    pub edition: i64,
    pub body: String,
    pub origin: String,
    pub page: Option<u32>,
}

pub fn list(c: &Connection, edition: i64) -> Result<Vec<Note>, PortError> {
    let mut query = c
        .prepare("SELECT id,body,origin,page FROM reference_note LEFT JOIN group_note_page ON note_id=id WHERE edition_id=?1 ORDER BY id")
        .map_err(storage)?;
    let rows = query
        .query_map([edition], |r| {
            Ok(Note {
                id: r.get(0)?,
                edition,
                body: r.get(1)?,
                origin: r.get(2)?,
                page: r.get(3)?,
            })
        })
        .map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}

pub fn change_tx(c: &Connection, old: &Note, text: Option<&str>) -> Result<(), PortError> {
    let changed=match text {
        Some(body)=>c.execute("UPDATE reference_note SET body=?5 WHERE id=?1 AND edition_id=?2 AND origin=?3 AND body=?4",params![old.id,old.edition,old.origin,old.body,body]),
        None=>c.execute("DELETE FROM reference_note WHERE id=?1 AND edition_id=?2 AND origin=?3 AND body=?4",params![old.id,old.edition,old.origin,old.body]),
    }.map_err(storage)?;
    if changed != 1 {
        return Err(PortError::Conflict("note".into()));
    }
    Ok(())
}

pub fn group_note_tx(c: &Connection, edition: i64, page: u32, body: &str) -> Result<(), PortError> {
    let id = add_tx(c, edition, body, "user")?;
    c.execute(
        "INSERT INTO group_note_page(note_id,page) VALUES(?1,?2)",
        params![id, page],
    )
    .map_err(storage)?;
    Ok(())
}
