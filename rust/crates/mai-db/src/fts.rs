use mai_core::ports::{PortError, SearchIndex};
use rusqlite::{params, Connection};

use crate::pool::DbPool;

pub struct FtsIndexer;

impl FtsIndexer {
    pub fn upsert_for_edition_tx(conn: &Connection, edition_id: i64) -> Result<(), PortError> {
        conn.execute("DELETE FROM search WHERE rowid = ?1", params![edition_id])
            .map_err(|e| PortError::Storage(format!("FTS delete failed: {e}")))?;

        conn.execute(
            "INSERT INTO search(rowid, title, authors, series, publisher, tags)
             SELECT
               e.id,
               COALESCE(NULLIF(e.title,''), w.title, ''),
               COALESCE((
                 SELECT GROUP_CONCAT(DISTINCT a.name)
                 FROM work_author wa
                 JOIN author a ON a.id = wa.author_id
                 WHERE wa.work_id = w.id
               ), ''),
               COALESCE((
                 SELECT GROUP_CONCAT(DISTINCT s.name)
                 FROM series_entry se
                 JOIN series s ON s.id = se.series_id
                 WHERE se.work_id = w.id
               ), ''),
               COALESCE(e.publisher, ''),
               COALESCE((
                 SELECT GROUP_CONCAT(DISTINCT t.name)
                 FROM book_tag bt
                 JOIN tag t ON t.id = bt.tag_id
                 WHERE bt.edition_id = e.id
               ), '')
             FROM edition e
             LEFT JOIN work w ON w.id = e.work_id
             WHERE e.id = ?1",
            params![edition_id],
        )
        .map_err(|e| PortError::Storage(format!("FTS insert failed: {e}")))?;

        Ok(())
    }

    pub fn delete_for_edition_tx(conn: &Connection, edition_id: i64) -> Result<(), PortError> {
        conn.execute("DELETE FROM search WHERE rowid = ?1", params![edition_id])
            .map_err(|e| PortError::Storage(format!("FTS delete failed: {e}")))?;
        Ok(())
    }

    pub fn search_edition_ids_conn(
        conn: &Connection,
        query: &str,
        limit: usize,
    ) -> Result<Vec<i64>, PortError> {
        let mut stmt = conn
            .prepare("SELECT DISTINCT rowid FROM search WHERE search MATCH ?1 AND rowid NOT IN (SELECT edition_id FROM trash) LIMIT ?2")
            .map_err(|e| PortError::Storage(format!("FTS search prepare failed: {e}")))?;
        let rows = stmt
            .query_map(params![query, limit as i64], |row| row.get::<_, i64>(0))
            .map_err(|e| PortError::Storage(format!("FTS search query failed: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| PortError::Storage(format!("FTS search collect failed: {e}")))?;
        Ok(rows)
    }
}

pub struct SqliteSearchIndex<'a> {
    pool: &'a DbPool,
}

impl<'a> SqliteSearchIndex<'a> {
    pub fn new(pool: &'a DbPool) -> Self {
        Self { pool }
    }
}

impl SearchIndex for SqliteSearchIndex<'_> {
    fn upsert_for_edition(&self, edition_id: i64) -> Result<(), PortError> {
        self.pool
            .write_immediate(|conn| FtsIndexer::upsert_for_edition_tx(conn, edition_id))
    }

    fn delete_for_edition(&self, edition_id: i64) -> Result<(), PortError> {
        self.pool
            .write_immediate(|conn| FtsIndexer::delete_for_edition_tx(conn, edition_id))
    }

    fn search_edition_ids(&self, query: &str, limit: usize) -> Result<Vec<i64>, PortError> {
        self.pool
            .read(|conn| FtsIndexer::search_edition_ids_conn(conn, query, limit))
    }
}
