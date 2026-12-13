use std::collections::HashMap;

use mai_core::domain::{CollectionRow, CollectionsSummary};
use mai_core::ports::PortError;
use rusqlite::{params, Connection, OptionalExtension};

use crate::time::now_utc_sqlite;

pub fn list_collections_conn(conn: &Connection) -> Result<CollectionsSummary, PortError> {
    let total_editions: i64 = conn
        .query_row("SELECT COUNT(*) FROM active_edition", [], |r| r.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let unfiled_count: i64 = conn
        .query_row(
            "SELECT COUNT(e.id)
             FROM active_edition e
             LEFT JOIN collection_item ci ON ci.edition_id = e.id
             WHERE ci.edition_id IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let mut count_stmt = conn
        .prepare("SELECT collection_id, COUNT(edition_id) FROM collection_item WHERE edition_id NOT IN (SELECT edition_id FROM trash) GROUP BY collection_id")
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let count_rows = count_stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    for item in count_rows {
        let (cid, cnt) = item.map_err(|e| PortError::Storage(e.to_string()))?;
        counts.insert(cid, cnt);
    }

    let mut stmt = conn
        .prepare("SELECT id, name, parent_id FROM collection ORDER BY name ASC")
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let items = stmt
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            Ok(CollectionRow {
                id,
                name: r.get(1)?,
                parent_id: r.get(2)?,
                item_count: *counts.get(&id).unwrap_or(&0),
            })
        })
        .map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    Ok(CollectionsSummary {
        total_editions,
        unfiled_count,
        items,
    })
}

pub fn collection_ids_for_book_conn(conn: &Connection, edition_id: i64) -> Result<Vec<i64>, PortError> {
    let mut stmt = conn.prepare("SELECT collection_id FROM collection_item WHERE edition_id = ?1")
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let rows = stmt.query_map(params![edition_id], |row| row.get(0))
        .map_err(|e| PortError::Storage(e.to_string()))?;
    rows.collect::<Result<_, _>>().map_err(|e| PortError::Storage(e.to_string()))
}

pub fn create_collection_tx(
    conn: &Connection,
    name: &str,
    parent_id: Option<i64>,
) -> Result<CollectionRow, PortError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(PortError::InvalidInput("Nome da coleção é obrigatório".to_string()));
    }

    if let Some(pid) = parent_id {
        let parent_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collection WHERE id = ?1)",
                params![pid],
                |r| r.get(0),
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        if !parent_exists {
            return Err(PortError::NotFound(format!(
                "Coleção pai {pid} não encontrada"
            )));
        }
        let dup: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collection WHERE parent_id = ?1 AND name = ?2)",
                params![pid, trimmed],
                |r| r.get(0),
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        if dup {
            return Err(PortError::Conflict(format!(
                "Coleção '{trimmed}' já existe sob parent_id={pid}"
            )));
        }
    } else {
        // SQLite UNIQUE(parent_id, name) permits multiple NULL parent_id rows; enforce explicitly.
        let dup: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collection WHERE parent_id IS NULL AND name = ?1)",
                params![trimmed],
                |r| r.get(0),
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        if dup {
            return Err(PortError::Conflict(format!(
                "Coleção raiz '{trimmed}' já existe"
            )));
        }
    }

    conn.execute(
        "INSERT INTO collection(name, parent_id) VALUES (?1, ?2)",
        params![trimmed, parent_id],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;
    let id = conn.last_insert_rowid();

    Ok(CollectionRow {
        id,
        name: trimmed.to_string(),
        parent_id,
        item_count: 0,
    })
}

pub fn rename_collection_tx(
    conn: &Connection,
    collection_id: i64,
    name: &str,
) -> Result<(), PortError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(PortError::InvalidInput("Nome da coleção é obrigatório".to_string()));
    }

    let parent_id_opt: Option<Option<i64>> = conn
        .query_row(
            "SELECT parent_id FROM collection WHERE id = ?1",
            params![collection_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| PortError::Storage(e.to_string()))?;

    let Some(parent_id) = parent_id_opt else {
        return Err(PortError::NotFound(format!(
            "Coleção {collection_id} não encontrada"
        )));
    };

    let dup: bool = match parent_id {
        Some(pid) => conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collection WHERE parent_id = ?1 AND name = ?2 AND id != ?3)",
                params![pid, trimmed, collection_id],
                |r| r.get(0),
            )
            .map_err(|e| PortError::Storage(e.to_string()))?,
        None => conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collection WHERE parent_id IS NULL AND name = ?1 AND id != ?2)",
                params![trimmed, collection_id],
                |r| r.get(0),
            )
            .map_err(|e| PortError::Storage(e.to_string()))?,
    };
    if dup {
        return Err(PortError::Conflict(format!(
            "Já existe uma coleção irmã chamada '{trimmed}'"
        )));
    }

    let now = now_utc_sqlite();
    conn.execute(
        "UPDATE collection SET name = ?1, updated_at = ?2 WHERE id = ?3",
        params![trimmed, &now, collection_id],
    )
    .map_err(|e| PortError::Storage(e.to_string()))?;

    Ok(())
}

pub fn delete_collection_tx(conn: &Connection, collection_id: i64) -> Result<bool, PortError> {
    let affected = conn
        .execute("DELETE FROM collection WHERE id = ?1", params![collection_id])
        .map_err(|e| PortError::Storage(e.to_string()))?;
    Ok(affected > 0)
}

pub fn add_collection_items_tx(
    conn: &Connection,
    collection_id: i64,
    edition_ids: &[i64],
) -> Result<usize, PortError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM collection WHERE id = ?1)",
            params![collection_id],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    if !exists {
        return Err(PortError::NotFound(format!(
            "Coleção {collection_id} não encontrada"
        )));
    }

    let mut added = 0usize;
    for &eid in edition_ids {
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO collection_item(collection_id, edition_id) VALUES (?1, ?2)",
                params![collection_id, eid],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        added += changed;
    }
    Ok(added)
}

pub fn remove_collection_items_tx(
    conn: &Connection,
    collection_id: i64,
    edition_ids: &[i64],
) -> Result<usize, PortError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM collection WHERE id = ?1)",
            params![collection_id],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    if !exists {
        return Err(PortError::NotFound(format!(
            "Coleção {collection_id} não encontrada"
        )));
    }

    let mut removed = 0usize;
    for &eid in edition_ids {
        let changed = conn
            .execute(
                "DELETE FROM collection_item WHERE collection_id = ?1 AND edition_id = ?2",
                params![collection_id, eid],
            )
            .map_err(|e| PortError::Storage(e.to_string()))?;
        removed += changed;
    }
    Ok(removed)
}
