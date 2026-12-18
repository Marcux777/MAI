use mai_core::ports::PortError;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, OpenFlags};

use crate::catalog_lock::CatalogLock;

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

pub fn current_journal_mode(conn: &Connection) -> Result<String, PortError> {
    conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
        .map(|s| s.to_lowercase())
        .map_err(|e| PortError::Storage(format!("failed to read journal_mode: {e}")))
}

/// Inside a transaction of the caller (the migration of `mai_runtime::catalog`, §A0 item 9) it runs
/// as part of it; otherwise in a transaction of its own.
fn migrate_legacy_fts(conn: &Connection) -> Result<(), PortError> {
    let own_transaction = conn.is_autocommit();
    if own_transaction {
        conn.execute_batch("BEGIN IMMEDIATE;")
            .map_err(|e| PortError::Storage(format!("failed to begin FTS migration: {e}")))?;
    }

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
            .map_err(|e| {
                PortError::Storage(format!(
                    "failed to rebuild FTS5 from vw_edition_search: {e}"
                ))
            })?;
        }
        Ok(())
    })();

    if !own_transaction {
        return result;
    }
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

const CSL_INDEXES_SQL: &str = "
CREATE INDEX IF NOT EXISTS idx_edition_container_title ON edition(container_title);
CREATE INDEX IF NOT EXISTS idx_edition_issued ON edition(issued);
CREATE UNIQUE INDEX IF NOT EXISTS idx_edition_citation_key ON edition(citation_key) WHERE citation_key IS NOT NULL;
";

/// As colunas CSL da `edition`, com o mesmo texto do `schema.sql` (decisao-csl, K1).
fn csl_columns() -> [(&'static str, String); 8] {
    let types = mai_core::csl::CSL_TYPES
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    [
        ("item_type", format!("TEXT NOT NULL DEFAULT 'book' CHECK (item_type IN ({types}))")),
        (
            "csl_json",
            "TEXT CHECK (csl_json IS NULL OR (length(csl_json) <= 65536 AND json_valid(csl_json) AND json_type(csl_json) = 'object'))".into(),
        ),
        ("container_title", "TEXT".into()),
        (
            "issued",
            "TEXT CHECK (issued IS NULL OR issued GLOB '[0-9][0-9][0-9][0-9]' OR issued GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]' \
             OR issued GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]')"
                .into(),
        ),
        ("volume", "TEXT".into()),
        ("issue", "TEXT".into()),
        ("page", "TEXT".into()),
        ("citation_key", "TEXT CHECK (citation_key IS NULL OR citation_key <> '')".into()),
    ]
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

    for (column, ddl) in csl_columns() {
        if !ed_cols.iter().any(|c| c == column) {
            conn.execute(
                &format!("ALTER TABLE edition ADD COLUMN {column} {ddl}"),
                [],
            )
            .map_err(|e| PortError::Storage(format!("failed to add edition.{column}: {e}")))?;
        }
    }
    // Depois das colunas: num acervo antigo, o `schema.sql` não as cria (o `CREATE TABLE` já existe).
    conn.execute_batch(CSL_INDEXES_SQL)
        .map_err(|e| PortError::Storage(format!("failed to create the CSL indexes: {e}")))?;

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
        .map_err(|e| {
            PortError::Storage(format!("failed to add organize_op.displaced_file_id: {e}"))
        })?;
    }
    if !op_cols.iter().any(|c| c == "displaced_keep_path") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN displaced_keep_path TEXT",
            [],
        )
        .map_err(|e| {
            PortError::Storage(format!(
                "failed to add organize_op.displaced_keep_path: {e}"
            ))
        })?;
    }
    if !op_cols.iter().any(|c| c == "staging_tmp_path") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN staging_tmp_path TEXT",
            [],
        )
        .map_err(|e| {
            PortError::Storage(format!("failed to add organize_op.staging_tmp_path: {e}"))
        })?;
    }
    if !op_cols.iter().any(|c| c == "staging_tmp_dev") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN staging_tmp_dev INTEGER",
            [],
        )
        .map_err(|e| {
            PortError::Storage(format!("failed to add organize_op.staging_tmp_dev: {e}"))
        })?;
    }
    if !op_cols.iter().any(|c| c == "staging_tmp_ino") {
        conn.execute(
            "ALTER TABLE organize_op ADD COLUMN staging_tmp_ino INTEGER",
            [],
        )
        .map_err(|e| {
            PortError::Storage(format!("failed to add organize_op.staging_tmp_ino: {e}"))
        })?;
    }
    if !table_columns(conn, "collection")?.iter().any(|c| c == "description") {
        conn.execute(
            "ALTER TABLE collection ADD COLUMN description TEXT CHECK (description IS NULL OR length(description) <= 500)",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add collection.description: {e}")))?;
    }
    let reading_cols = table_columns(conn, "reading")?;
    if !reading_cols.iter().any(|c| c == "current_page") {
        conn.execute(
            "ALTER TABLE reading ADD COLUMN current_page INTEGER CHECK (current_page IS NULL OR (typeof(current_page) = 'integer' AND current_page >= 0 AND current_page <= 2147483647))",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add reading.current_page: {e}")))?;
    }
    if !reading_cols.iter().any(|c| c == "progress_percentage") {
        conn.execute(
            "ALTER TABLE reading ADD COLUMN progress_percentage INTEGER CHECK (progress_percentage IS NULL OR (typeof(progress_percentage) = 'integer' AND progress_percentage >= 0 AND progress_percentage <= 100))
            CHECK (current_page IS NULL OR progress_percentage IS NULL)",
            [],
        )
        .map_err(|e| PortError::Storage(format!("failed to add reading.progress_percentage: {e}")))?;
    }
    Ok(())
}

/// How `open_and_init` treats the structure of the locked database (spec §A0, item 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitMode {
    /// `needs` is empty: NO DDL runs (no `schema.sql`, additive columns nor `journal_mode`),
    /// enforced by an authorizer for the duration of the open; per-connection PRAGMAs
    /// (`foreign_keys`, `busy_timeout`, `synchronous`) still apply (VSDD seq. 1741, V3).
    NoChanges,
    /// The file `mai-init-db --create` has just created in this process (empty): apply the schema.
    Fresh,
}

/// The structural migration (WAL first, before any other change; then the legacy FTS rebuild,
/// `schema.sql` and the additive columns). Run by `mai_runtime::catalog` on the inspection copy
/// (to compute `needs`) and, after the verified backup, on the real database in exclusive mode.
pub fn apply_migrations(conn: &Connection) -> Result<(), PortError> {
    enable_wal(conn)?;
    apply_structure(conn)
}

/// The first step of the migration: `journal_mode = WAL` (it cannot run inside a transaction).
pub fn enable_wal(conn: &Connection) -> Result<(), PortError> {
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
        .map_err(|e| PortError::Storage(format!("failed to enable WAL: {e}")))
}

/// The rest of the migration (legacy FTS rebuild, `schema.sql`, additive columns). It opens no
/// transaction of its own when the caller has one, so a later failure in the same transaction
/// (the refused external SQL of §A0 item 9) rolls all of it back.
pub fn apply_structure(conn: &Connection) -> Result<(), PortError> {
    if has_legacy_fts(conn)? {
        migrate_legacy_fts(conn)?;
    }
    let seed_ratings: bool = conn.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reading_rating')",
        [], |r| r.get(0)).map_err(|e| PortError::Storage(e.to_string()))?;
    apply_schema_sql(conn)?;
    ensure_additive_columns(conn)?;
    migrate_reading_progress(conn)?;
    migrate_read_status_to_reading(conn)?;
    if seed_ratings {
        conn.execute_batch("INSERT INTO reading_rating(reading_id,rating)
            SELECT r.id,e.rating FROM edition e JOIN reading r ON r.edition_id=e.id
            WHERE e.rating IS NOT NULL AND r.number=(SELECT MAX(number) FROM reading WHERE edition_id=e.id)")
            .map_err(|e| PortError::Storage(e.to_string()))?;
    }
    Ok(())
}

/// Normaliza apenas a tabela preliminar de RF-PRG-01. Chamado pelo fluxo de inspeção,
/// autorização, backup e exclusividade do catálogo, nunca ao abrir com NoChanges.
/// Não arredonda nem descarta dados inválidos: recusa a migração inteira.
fn migrate_reading_progress(conn: &Connection) -> Result<(), PortError> {
    let ddl: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='reading'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let normalize = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_lowercase()
    };
    let canonical = SCHEMA_SQL
        .split("CREATE TABLE IF NOT EXISTS reading (")
        .nth(1)
        .and_then(|s| s.split_once("\n);"))
        .map(|(s, _)| s)
        .ok_or_else(|| PortError::Storage("missing reading schema".into()))?;
    let expected: Vec<_> = canonical
        .lines()
        .filter(|s| s.contains("current_page") || s.contains("progress_percentage"))
        .collect();
    let normalized = normalize(&ddl);
    if expected
        .iter()
        .all(|s| normalized.contains(&normalize(s.trim_end_matches(','))))
    {
        return Ok(());
    }
    let columns = "id, edition_id, number, status, started_on, finished_on, stopped_at_page, created_at, updated_at, current_page, progress_percentage";
    let known: Vec<_> = columns.split(", ").collect();
    if table_columns(conn, "reading")?
        .iter()
        .any(|c| !known.contains(&c.as_str()))
    {
        return Err(PortError::Storage(
            "reading progress migration refused: unknown columns".into(),
        ));
    }
    // Preserve explicit indexes/triggers; UNIQUE is part of the canonical table.
    let extras = conn.prepare("SELECT sql FROM sqlite_master WHERE tbl_name='reading' AND type IN ('index','trigger') AND sql IS NOT NULL")
        .map_err(|e| PortError::Storage(e.to_string()))?
        .query_map([], |r| r.get::<_, String>(0)).map_err(|e| PortError::Storage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>().map_err(|e| PortError::Storage(e.to_string()))?;
    conn.execute_batch("SAVEPOINT reading_progress_migration")
        .map_err(|e| PortError::Storage(e.to_string()))?;
    let result = (|| {
        let invalid: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM reading WHERE
             (current_page IS NOT NULL AND (typeof(current_page) NOT IN ('integer','real') OR current_page < 0 OR current_page > 2147483647 OR current_page != CAST(current_page AS INTEGER))) OR
             (progress_percentage IS NOT NULL AND (typeof(progress_percentage) NOT IN ('integer','real') OR progress_percentage < 0 OR progress_percentage > 100 OR progress_percentage != CAST(progress_percentage AS INTEGER))) OR
             (current_page IS NOT NULL AND progress_percentage IS NOT NULL))", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if invalid {
            return Err(
                "fractional, out-of-range or conflicting progress values in reading".to_string(),
            );
        }
        conn.execute_batch(&format!(
            "CREATE TABLE reading_progress_new ({canonical}\n);"
        )).map_err(|e| e.to_string())?;
        conn.execute_batch(&format!("INSERT INTO reading_progress_new ({columns}) SELECT id, edition_id, number, status, started_on, finished_on, stopped_at_page, created_at, updated_at, CAST(current_page AS INTEGER), CAST(progress_percentage AS INTEGER) FROM reading; DROP TABLE reading; ALTER TABLE reading_progress_new RENAME TO reading;")).map_err(|e| e.to_string())?;
        for sql in extras {
            conn.execute_batch(&sql).map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
    })();
    match result {
        Ok(()) => conn
            .execute_batch("RELEASE reading_progress_migration")
            .map_err(|e| PortError::Storage(e.to_string())),
        Err(error) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO reading_progress_migration; RELEASE reading_progress_migration;",
            );
            Err(PortError::Storage(format!(
                "reading progress migration refused (invalid legacy data or schema): {error}"
            )))
        }
    }
}

/// Popula a tabela `reading` a partir do `edition.read_status` antigo (`unread`/`read`).
///
/// Cada edição marcada `read` ganha uma leitura `read` (número 1); `unread` não vira linha nenhuma
/// (o livro fica "want_to_read" por ausência de leitura, RN-02). Idempotente: só insere onde ainda
/// não há leitura para a edição, então reabrir o banco não duplica nada. A coluna `read_status`
/// permanece (mudança aditiva), apenas deixa de ser a fonte da verdade.
fn migrate_read_status_to_reading(conn: &Connection) -> Result<(), PortError> {
    // Sem a coluna antiga não há o que migrar (banco já nasceu sem ela).
    if !table_columns(conn, "edition")?
        .iter()
        .any(|c| c == "read_status")
    {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO reading (edition_id, number, status)
         SELECT e.id, 1, 'read'
           FROM edition e
          WHERE e.read_status = 'read'
            AND NOT EXISTS (SELECT 1 FROM reading r WHERE r.edition_id = e.id)",
        [],
    )
    .map_err(|e| PortError::Storage(format!("failed to seed reading from read_status: {e}")))?;
    Ok(())
}

/// The `search_config` statement of `db/schema.sql`. Once the FTS5 table `search` exists, its
/// shadow table has this very name, so the statement is a no-op; under
/// `SQLITE_DBCONFIG_DEFENSIVE` (required for the inspection copy, §A0 item 5) SQLite refuses even
/// to parse it ("object name reserved for internal use"). Its `IF NOT EXISTS` is therefore done
/// here, with the same result with or without DEFENSIVE.
const SEARCH_CONFIG_STMT: &str = "CREATE TABLE IF NOT EXISTS search_config (
  key   TEXT PRIMARY KEY,
  value TEXT
);";

fn apply_schema_sql(conn: &Connection) -> Result<(), PortError> {
    let (before, after) = SCHEMA_SQL.split_once(SEARCH_CONFIG_STMT).ok_or_else(|| {
        PortError::Storage("schema.sql: search_config statement not found".into())
    })?;
    let run = |sql: &str| {
        conn.execute_batch(sql)
            .map_err(|e| PortError::Storage(format!("failed to apply schema.sql: {e}")))
    };
    run(before)?;
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'search_config')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| PortError::Storage(format!("failed to inspect sqlite_master: {e}")))?;
    if !exists {
        run(SEARCH_CONFIG_STMT)?;
    }
    run(after)
}

/// Opens the writer connection of the LOCKED database (never creates it, never follows a link),
/// verifies its identity against the lock (AC-8) and applies `mode`.
pub fn open_and_init(lock: &CatalogLock, mode: InitMode) -> Result<Connection, PortError> {
    let conn = open_locked_connection(lock, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    match mode {
        InitMode::Fresh => {
            configure_connection(&conn)?;
            apply_migrations(&conn)?;
        }
        InitMode::NoChanges => {
            conn.authorizer(Some(refuse_ddl));
            let r = configure_connection(&conn).and_then(|()| {
                conn.execute_batch("PRAGMA synchronous = NORMAL;")
                    .map_err(|e| PortError::Storage(format!("failed to set synchronous: {e}")))
            });
            conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
            r?;
        }
    }
    Ok(conn)
}

/// A connection on the locked file (`flags` plus `NOFOLLOW`, never `CREATE`), identity verified.
pub fn open_locked_connection(
    lock: &CatalogLock,
    flags: OpenFlags,
) -> Result<Connection, PortError> {
    let conn = Connection::open_with_flags(
        lock.path(),
        (flags - OpenFlags::SQLITE_OPEN_CREATE) | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| PortError::Storage(format!("failed to open database: {e}")))?;
    lock.verify_connection(&conn)?;
    Ok(conn)
}

/// Authorizer of the `NoChanges` open: every schema change and `PRAGMA journal_mode` is refused;
/// the per-connection PRAGMAs `foreign_keys`, `busy_timeout` and `synchronous` are allowed.
fn refuse_ddl(ctx: AuthContext<'_>) -> Authorization {
    match ctx.action {
        AuthAction::Pragma { pragma_name, .. } => {
            if matches!(
                pragma_name.to_ascii_lowercase().as_str(),
                "foreign_keys" | "busy_timeout" | "synchronous"
            ) {
                Authorization::Allow
            } else {
                Authorization::Deny
            }
        }
        AuthAction::Read { .. } | AuthAction::Select | AuthAction::Function { .. } => {
            Authorization::Allow
        }
        _ => Authorization::Deny,
    }
}
