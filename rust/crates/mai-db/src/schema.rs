use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use mai_core::ports::PortError;
use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};

pub const SCHEMA_SQL: &str = include_str!("../../../../db/schema.sql");

const FTS_CREATE_SQL: &str = "CREATE VIRTUAL TABLE IF NOT EXISTS search
USING fts5(
  title,
  authors,
  series,
  publisher,
  tags,
  content='',
  contentless_delete=1,
  tokenize = 'unicode61 remove_diacritics 2'
)";

const FTS_TRIGGERS_SQL: &[&str] = &[
    "CREATE TRIGGER IF NOT EXISTS trg_search_insert
AFTER INSERT ON edition BEGIN
  INSERT INTO search(rowid, title, authors, series, publisher, tags)
  SELECT NEW.id, title, authors, series, publisher, tags
    FROM vw_edition_search
   WHERE edition_id = NEW.id;
END",
    "CREATE TRIGGER IF NOT EXISTS trg_search_update
AFTER UPDATE ON edition BEGIN
  DELETE FROM search WHERE rowid = OLD.id;
  INSERT INTO search(rowid, title, authors, series, publisher, tags)
  SELECT NEW.id, title, authors, series, publisher, tags
    FROM vw_edition_search
   WHERE edition_id = NEW.id;
END",
    "CREATE TRIGGER IF NOT EXISTS trg_search_delete
AFTER DELETE ON edition BEGIN
  DELETE FROM search WHERE rowid = OLD.id;
END",
];

pub fn configure_connection(conn: &Connection) -> Result<(), PortError> {
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")
        .map_err(|e| PortError::Storage(format!("failed to set connection pragmas: {e}")))
}

fn is_non_empty_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file() && m.len() > 0).unwrap_or(false)
}

fn backup_and_verify_with<F>(
    src: &Connection,
    db_path: &Path,
    verify_backup: F,
) -> Result<PathBuf, PortError>
where
    F: FnOnce(&Path) -> Result<(), PortError>,
{
    let ts = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let backup_path = PathBuf::from(format!("{}.bak.{ts}", db_path.display()));

    let res: Result<(), PortError> = (|| {
        let mut dst = Connection::open_with_flags(
            &backup_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(|e| PortError::Storage(format!("failed to open backup {}: {e}", backup_path.display())))?;

        {
            let backup = Backup::new(src, &mut dst)
                .map_err(|e| PortError::Storage(format!("failed to init online backup: {e}")))?;
            backup
                .run_to_completion(100, Duration::from_millis(10), None)
                .map_err(|e| PortError::Storage(format!("online backup failed: {e}")))?;
        }
        drop(dst);

        verify_backup(&backup_path)
    })();

    if res.is_err() {
        let _ = fs::remove_file(&backup_path);
    }
    res.map(|()| backup_path)
}

fn default_verify_backup(backup_path: &Path) -> Result<(), PortError> {
    let check_conn = Connection::open_with_flags(backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| PortError::Storage(format!("failed to reopen backup for integrity_check: {e}")))?;
    let integrity: String = check_conn
        .query_row("PRAGMA integrity_check;", [], |row| row.get(0))
        .map_err(|e| PortError::Storage(format!("PRAGMA integrity_check failed: {e}")))?;
    if integrity != "ok" {
        return Err(PortError::Storage(format!(
            "backup integrity_check returned '{integrity}', expected 'ok'"
        )));
    }
    Ok(())
}

fn has_legacy_fts(conn: &Connection) -> Result<bool, PortError> {
    let ddl: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='search'",
            [],
            |row| row.get(0),
        )
        .ok();
    let Some(sql) = ddl else {
        return Ok(false);
    };
    let normalized: String = sql
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect();
    Ok(!normalized.contains("contentless_delete=1"))
}

fn current_journal_mode(conn: &Connection) -> Result<String, PortError> {
    conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
        .map(|s| s.to_lowercase())
        .map_err(|e| PortError::Storage(format!("failed to read journal_mode: {e}")))
}

fn has_existing_objects(conn: &Connection) -> Result<bool, PortError> {
    let count: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .map_err(|e| PortError::Storage(format!("failed to inspect sqlite_master: {e}")))?;
    Ok(count > 0)
}

fn migrate_legacy_fts(conn: &Connection) -> Result<(), PortError> {
    conn.execute_batch("BEGIN IMMEDIATE;")
        .map_err(|e| PortError::Storage(format!("failed to begin FTS migration: {e}")))?;

    let result: Result<(), PortError> = (|| {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS trg_search_insert;
             DROP TRIGGER IF EXISTS trg_search_update;
             DROP TRIGGER IF EXISTS trg_search_delete;
             DROP TABLE IF EXISTS search;",
        )
        .map_err(|e| PortError::Storage(format!("failed to drop legacy search table: {e}")))?;

        conn.execute_batch(FTS_CREATE_SQL)
            .map_err(|e| PortError::Storage(format!("failed to recreate search FTS5: {e}")))?;

        for trig in FTS_TRIGGERS_SQL {
            conn.execute_batch(trig)
                .map_err(|e| PortError::Storage(format!("failed to recreate FTS trigger: {e}")))?;
        }

        let has_view: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='view' AND name='vw_edition_search')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);

        if has_view {
            conn.execute(
                "INSERT INTO search(rowid, title, authors, series, publisher, tags)
                 SELECT edition_id, COALESCE(title, ''), COALESCE(authors, ''),
                        COALESCE(series, ''), COALESCE(publisher, ''), COALESCE(tags, '')
                   FROM vw_edition_search",
                [],
            )
            .map_err(|e| PortError::Storage(format!("failed to rebuild FTS5 from vw_edition_search: {e}")))?;
        }
        Ok(())
    })();

    if result.is_ok() {
        conn.execute_batch("COMMIT;")
            .map_err(|e| PortError::Storage(format!("failed to commit FTS migration: {e}")))?;
    } else {
        let _ = conn.execute_batch("ROLLBACK;");
    }
    result
}

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>, PortError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| PortError::Storage(format!("PRAGMA table_info({table}) failed: {e}")))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| PortError::Storage(format!("query_map table_info({table}) failed: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PortError::Storage(format!("collect table_info({table}) failed: {e}")))?;
    Ok(cols)
}

fn ensure_additive_columns(conn: &Connection) -> Result<(), PortError> {
    let ed_cols = table_columns(conn, "edition")?;
    if !ed_cols.iter().any(|c| c == "rating") {
        conn.execute(
            "ALTER TABLE edition ADD COLUMN rating REAL CHECK (rating IS NULL OR (rating >= 0 AND rating <= 5))",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add edition.rating: {e}")))?;
    }
    if !ed_cols.iter().any(|c| c == "read_status") {
        conn.execute(
            "ALTER TABLE edition ADD COLUMN read_status TEXT NOT NULL DEFAULT 'unread' CHECK (read_status IN ('unread', 'read'))",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add edition.read_status: {e}")))?;
    }

    let task_cols = table_columns(conn, "task")?;
    if !task_cols.iter().any(|c| c == "attempts") {
        conn.execute(
            "ALTER TABLE task ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add task.attempts: {e}")))?;
    }

    let op_cols = table_columns(conn, "organize_op")?;
    if !op_cols.iter().any(|c| c == "displaced_file_id") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN displaced_file_id INTEGER",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add organize_op.displaced_file_id: {e}")))?;
    }
    if !op_cols.iter().any(|c| c == "displaced_keep_path") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN displaced_keep_path TEXT",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add organize_op.displaced_keep_path: {e}")))?;
    }
    if !op_cols.iter().any(|c| c == "staging_tmp_path") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN staging_tmp_path TEXT",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add organize_op.staging_tmp_path: {e}")))?;
    }
    if !op_cols.iter().any(|c| c == "staging_tmp_dev") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN staging_tmp_dev INTEGER",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add organize_op.staging_tmp_dev: {e}")))?;
    }
    if !op_cols.iter().any(|c| c == "staging_tmp_ino") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN staging_tmp_ino INTEGER",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add organize_op.staging_tmp_ino: {e}")))?;
    }

    Ok(())
}

/// Opens `db_path`, performs a verified online backup before WAL/FTS migration on pre-existing
/// non-empty databases, applies `db/schema.sql`, and ensures additive columns idempotently.
pub fn open_and_init(db_path: &Path) -> Result<(Connection, Option<PathBuf>), PortError> {
    open_and_init_with_checker(db_path, default_verify_backup)
}

pub fn open_and_init_with_checker<F>(
    db_path: &Path,
    verify_backup: F,
) -> Result<(Connection, Option<PathBuf>), PortError>
where
    F: FnOnce(&Path) -> Result<(), PortError>,
{
    if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| PortError::Io(format!("failed to create db parent {}: {e}", parent.display())))?;
    }

    let existed_non_empty = is_non_empty_file(db_path);
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
    .map_err(|e| PortError::Storage(format!("failed to open {}: {e}", db_path.display())))?;

    configure_connection(&conn)?;

    let legacy_fts = has_legacy_fts(&conn)?;
    let journal = current_journal_mode(&conn)?;
    let has_objects = has_existing_objects(&conn)?;

    let mut backup_created = None;
    if existed_non_empty && has_objects && (journal != "wal" || legacy_fts) {
        backup_created = Some(backup_and_verify_with(&conn, db_path, verify_backup)?);
    }

    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
        .map_err(|e| PortError::Storage(format!("failed to enable WAL: {e}")))?;

    if legacy_fts {
        migrate_legacy_fts(&conn)?;
    }

    conn.execute_batch(SCHEMA_SQL)
        .map_err(|e| PortError::Storage(format!("failed to apply schema.sql: {e}")))?;

    ensure_additive_columns(&conn)?;

    Ok((conn, backup_created))
}
