from __future__ import annotations

import argparse
import sqlite3
import sys
from datetime import UTC, datetime
from pathlib import Path

from mai.core.config import get_settings
from mai.core.logging import logger
from mai.db.session import get_engine

_FTS_CREATE_SQL = """
CREATE VIRTUAL TABLE IF NOT EXISTS search
USING fts5(
  title,
  authors,
  series,
  publisher,
  tags,
  content='',
  contentless_delete=1,
  tokenize = 'unicode61 remove_diacritics 2'
)
""".strip()

_FTS_TRIGGERS_SQL = (
    """
    CREATE TRIGGER IF NOT EXISTS trg_search_insert
    AFTER INSERT ON edition BEGIN
      INSERT INTO search(rowid, title, authors, series, publisher, tags)
      SELECT NEW.id, title, authors, series, publisher, tags
        FROM vw_edition_search
       WHERE edition_id = NEW.id;
    END
    """.strip(),
    """
    CREATE TRIGGER IF NOT EXISTS trg_search_update
    AFTER UPDATE ON edition BEGIN
      DELETE FROM search WHERE rowid = OLD.id;
      INSERT INTO search(rowid, title, authors, series, publisher, tags)
      SELECT NEW.id, title, authors, series, publisher, tags
        FROM vw_edition_search
       WHERE edition_id = NEW.id;
    END
    """.strip(),
    """
    CREATE TRIGGER IF NOT EXISTS trg_search_delete
    AFTER DELETE ON edition BEGIN
      DELETE FROM search WHERE rowid = OLD.id;
    END
    """.strip(),
)


def _resolve_schema_path(schema_path: Path | None, settings_path: Path) -> Path:
    path = schema_path or settings_path
    if not path.is_absolute() and not path.exists():
        meipass = getattr(sys, "_MEIPASS", None)
        if getattr(sys, "frozen", False) and meipass:
            bundled = Path(meipass) / path
            if bundled.exists():
                return bundled
        repo_candidate = Path(__file__).resolve().parents[3] / path
        if repo_candidate.exists():
            return repo_candidate
    return path


def _backup_and_verify_sqlite(src_conn: sqlite3.Connection, db_path: Path) -> Path:
    ts = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    backup_path = Path(f"{db_path}.bak.{ts}")
    try:
        with sqlite3.connect(backup_path) as dst_conn:
            src_conn.backup(dst_conn)
        with sqlite3.connect(backup_path) as check_conn:
            row = check_conn.execute("PRAGMA integrity_check").fetchone()
            if not row or row[0] != "ok":
                raise RuntimeError(f"Backup falhou em PRAGMA integrity_check: {row!r}")
    except Exception:
        if backup_path.exists():
            backup_path.unlink(missing_ok=True)
        raise
    return backup_path


def _migrate_legacy_fts_if_needed(raw, db_path: Path) -> None:
    row = raw.execute(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='search'"
    ).fetchone()
    if not row or not row[0]:
        return
    normalized_ddl = "".join(str(row[0]).lower().split())
    if "contentless_delete=1" in normalized_ddl:
        return

    src_conn = getattr(raw, "driver_connection", None) or getattr(raw, "connection", None) or raw
    if str(db_path) != ":memory:" and db_path.exists() and db_path.stat().st_size > 0:
        _backup_and_verify_sqlite(src_conn, db_path)

    raw.execute("BEGIN IMMEDIATE")
    try:
        raw.execute("DROP TRIGGER IF EXISTS trg_search_insert")
        raw.execute("DROP TRIGGER IF EXISTS trg_search_update")
        raw.execute("DROP TRIGGER IF EXISTS trg_search_delete")
        raw.execute("DROP TABLE IF EXISTS search")
        raw.execute(_FTS_CREATE_SQL)
        for trigger_sql in _FTS_TRIGGERS_SQL:
            raw.execute(trigger_sql)
        has_view = raw.execute(
            "SELECT 1 FROM sqlite_master WHERE type='view' AND name='vw_edition_search'"
        ).fetchone()
        if has_view:
            raw.execute(
                "INSERT INTO search(rowid, title, authors, series, publisher, tags) "
                "SELECT edition_id, COALESCE(title, ''), COALESCE(authors, ''), "
                "COALESCE(series, ''), COALESCE(publisher, ''), COALESCE(tags, '') "
                "FROM vw_edition_search"
            )
        raw.commit()
    except Exception:
        raw.rollback()
        raise


def apply_schema(schema_path: Path | None = None) -> None:
    settings = get_settings()
    path = _resolve_schema_path(schema_path, settings.schema_path)
    sql = path.read_text(encoding="utf-8")
    engine = get_engine()
    raw = engine.raw_connection()
    try:
        _migrate_legacy_fts_if_needed(raw, Path(settings.db_path))
        raw.executescript(sql)
        _ensure_edition_columns(raw)
        raw.commit()
    finally:
        raw.close()
    logger.info("Schema aplicado a %s", settings.db_path)


def _ensure_edition_columns(raw) -> None:
    cursor = raw.execute("PRAGMA table_info(edition)")
    existing = {row[1] for row in cursor.fetchall()}
    if "rating" not in existing:
        raw.execute(
            "ALTER TABLE edition ADD COLUMN rating REAL "
            "CHECK (rating IS NULL OR (rating >= 0 AND rating <= 5))"
        )
    if "read_status" not in existing:
        raw.execute(
            "ALTER TABLE edition ADD COLUMN read_status TEXT NOT NULL DEFAULT 'unread' "
            "CHECK (read_status IN ('unread', 'read'))"
        )


def main() -> None:
    parser = argparse.ArgumentParser(description="Inicializa o banco SQLite da MAI")
    parser.add_argument("--schema", type=Path, default=None, help="Caminho para o arquivo schema.sql")
    args = parser.parse_args()
    apply_schema(args.schema)


if __name__ == "__main__":
    main()
