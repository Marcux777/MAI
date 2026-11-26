from __future__ import annotations

import sqlite3
from pathlib import Path

from sqlalchemy import text

from mai.core.config import get_settings as settings_cache
from mai.db import models
from mai.db.indexer import upsert_for_edition
from mai.db.init import apply_schema
from mai.db.session import reset_engine, session_scope


def test_fts_rename_removes_old_term(temp_db):
    with session_scope() as session:
        work = models.Work(title="Alpha Chronicle", sort_title="alpha chronicle")
        session.add(work)
        session.flush()
        edition = models.Edition(work_id=work.id, title="Alpha Chronicle", read_status="unread")
        session.add(edition)
        session.flush()
        edition_id = edition.id

    with session_scope() as session:
        hits_before = session.execute(
            text("SELECT rowid FROM search WHERE search MATCH 'alpha'")
        ).fetchall()
        assert [row[0] for row in hits_before] == [edition_id]

        ed = session.get(models.Edition, edition_id)
        assert ed is not None
        ed.title = "Beta Chronicle"
        ed.work.title = "Beta Chronicle"
        session.flush()
        upsert_for_edition(session, edition_id)

    with session_scope() as session:
        hits_old = session.execute(
            text("SELECT rowid FROM search WHERE search MATCH 'alpha'")
        ).fetchall()
        assert hits_old == []

        hits_new = session.execute(
            text("SELECT rowid FROM search WHERE search MATCH 'beta'")
        ).fetchall()
        assert [row[0] for row in hits_new] == [edition_id]

        ed = session.get(models.Edition, edition_id)
        assert ed is not None
        session.delete(ed)
        session.flush()

    with session_scope() as session:
        hits_deleted = session.execute(
            text("SELECT rowid FROM search WHERE search MATCH 'beta'")
        ).fetchall()
        assert hits_deleted == []


def test_apply_schema_migrates_legacy_fts_with_online_backup(tmp_path, monkeypatch):
    db_path = tmp_path / "legacy.db"
    schema_text = Path("db/schema.sql").read_text(encoding="utf-8")
    legacy_sql = schema_text.replace("  contentless_delete=1,\n", "")
    assert "contentless_delete=1" not in legacy_sql

    with sqlite3.connect(db_path) as conn:
        conn.executescript(legacy_sql)
        conn.execute("INSERT INTO work(id, title, sort_title) VALUES (1, 'Alpha Legacy', 'alpha legacy')")
        conn.execute("INSERT INTO edition(id, work_id, title) VALUES (1, 1, 'Alpha Legacy')")
        conn.commit()

    monkeypatch.setenv("MAI_DB_PATH", str(db_path))
    settings_cache.cache_clear()
    reset_engine()
    try:
        apply_schema()

        backups = list(tmp_path.glob("legacy.db.bak.*"))
        assert len(backups) == 1
        with sqlite3.connect(backups[0]) as bconn:
            assert bconn.execute("PRAGMA integrity_check").fetchone()[0] == "ok"

        with sqlite3.connect(db_path) as conn:
            ddl = conn.execute(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='search'"
            ).fetchone()[0]
            assert "contentless_delete=1" in ddl.replace(" ", "").lower()

            # Renomear na tabela migrada deve apagar termo antigo
            conn.execute("UPDATE edition SET title = 'Gamma Legacy' WHERE id = 1")
            conn.commit()
            old_hits = conn.execute(
                "SELECT rowid FROM search WHERE search MATCH 'alpha'"
            ).fetchall()
            new_hits = conn.execute(
                "SELECT rowid FROM search WHERE search MATCH 'gamma'"
            ).fetchall()
            assert old_hits == []
            assert [r[0] for r in new_hits] == [1]

        # Idempotencia: segunda execucao nao cria novo backup
        apply_schema()
        backups_after = list(tmp_path.glob("legacy.db.bak.*"))
        assert len(backups_after) == 1
    finally:
        reset_engine()
        settings_cache.cache_clear()


def test_apply_schema_migrates_legacy_db_missing_rating_and_read_status(tmp_path, monkeypatch):
    db_path = tmp_path / "very_legacy.db"
    schema_text = Path("db/schema.sql").read_text(encoding="utf-8")
    legacy_sql = (
        schema_text.replace("  contentless_delete=1,\n", "")
        .replace(
            "  rating       REAL CHECK (rating IS NULL OR (rating >= 0 AND rating <= 5)),\n",
            "",
        )
        .replace(
            "  read_status  TEXT NOT NULL DEFAULT 'unread' CHECK (read_status IN ('unread', 'read')),\n",
            "",
        )
    )
    assert "read_status" not in legacy_sql

    with sqlite3.connect(db_path) as conn:
        conn.executescript(legacy_sql)
        conn.execute(
            "INSERT INTO work(id, title, sort_title) VALUES (1, 'Old Edition', 'old edition')"
        )
        conn.execute("INSERT INTO edition(id, work_id, title) VALUES (1, 1, 'Old Edition')")
        conn.commit()

    monkeypatch.setenv("MAI_DB_PATH", str(db_path))
    settings_cache.cache_clear()
    reset_engine()
    try:
        apply_schema()
        with sqlite3.connect(db_path) as conn:
            cols = {row[1] for row in conn.execute("PRAGMA table_info(edition)").fetchall()}
            assert {"rating", "read_status"} <= cols
            row = conn.execute("SELECT rating, read_status FROM edition WHERE id = 1").fetchone()
            assert row == (None, "unread")
    finally:
        reset_engine()
        settings_cache.cache_clear()
