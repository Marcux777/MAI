"""Testes de suporte ao modo empacotado (PyInstaller / sys.frozen)."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

from mai.core import config
from mai_qt import app as qt_app
from mai_qt import backend_runner


def test_managed_backend_uses_internal_api_when_frozen(monkeypatch, tmp_path):
    monkeypatch.setattr(sys, "frozen", True, raising=False)
    monkeypatch.setattr(backend_runner, "api_is_up", lambda _url, timeout=1.0: False)
    monkeypatch.setattr(backend_runner, "_log_path", lambda: tmp_path / "api.log")

    recorded: dict[str, object] = {}

    class FakeProc:
        def poll(self):
            return None

        def terminate(self):
            return None

        def wait(self, timeout=None):
            return 0

    def fake_popen(cmd, **kwargs):
        recorded["cmd"] = cmd
        recorded["kwargs"] = kwargs
        return FakeProc()

    monkeypatch.setattr(subprocess, "Popen", fake_popen)
    calls = {"n": 0}

    def fake_api_is_up(_url, timeout=1.0):
        calls["n"] += 1
        return calls["n"] >= 2

    monkeypatch.setattr(backend_runner, "api_is_up", fake_api_is_up)

    backend = backend_runner.ManagedBackend("http://127.0.0.1:8123")
    try:
        assert backend.ensure(wait_seconds=2.0) is True
    finally:
        backend.stop()

    assert recorded["cmd"] == [
        sys.executable,
        "--internal-api",
        "--host",
        "127.0.0.1",
        "--port",
        "8123",
    ]
    assert "-m" not in recorded["cmd"]
    assert "uvicorn" not in recorded["cmd"]


def test_app_main_internal_api_runs_uvicorn_without_qapplication(monkeypatch):
    import uvicorn

    from mai.main import app as mai_app

    run_calls: list[tuple[object, dict]] = []
    monkeypatch.setattr(
        uvicorn,
        "run",
        lambda app_obj, **kwargs: run_calls.append((app_obj, kwargs)),
    )

    def fail_qapp(*_args, **_kwargs):
        raise AssertionError("QApplication não deve ser instanciada em --internal-api")

    monkeypatch.setattr(qt_app, "QApplication", fail_qapp)
    monkeypatch.setattr(
        sys,
        "argv",
        ["mai-qt", "--internal-api", "--host", "127.0.0.1", "--port", "8123"],
    )

    qt_app.main()

    assert len(run_calls) == 1
    app_obj, kwargs = run_calls[0]
    assert app_obj is mai_app
    assert kwargs["host"] == "127.0.0.1"
    assert kwargs["port"] == 8123


def test_get_settings_frozen_resolves_paths_and_respects_env_override(monkeypatch, tmp_path):
    meipass = tmp_path / "meipass"
    (meipass / "db").mkdir(parents=True)
    (meipass / "db" / "schema.sql").write_text("-- schema", encoding="utf-8")

    anywhere = tmp_path / "anywhere"
    anywhere.mkdir()
    fake_home = tmp_path / "home"
    fake_home.mkdir()

    monkeypatch.chdir(anywhere)
    monkeypatch.setattr(Path, "home", lambda: fake_home)
    monkeypatch.setattr(sys, "frozen", True, raising=False)
    monkeypatch.setattr(sys, "_MEIPASS", str(meipass), raising=False)
    monkeypatch.delenv("MAI_DB_PATH", raising=False)
    monkeypatch.delenv("MAI_SCHEMA_PATH", raising=False)
    monkeypatch.delenv("MAI_UPLOAD_DIR", raising=False)
    config.get_settings.cache_clear()

    try:
        settings = config.get_settings()
        assert settings.schema_path == meipass / "db" / "schema.sql"
        assert settings.db_path == fake_home / ".mai" / "data" / "mai.db"
        assert settings.upload_dir == fake_home / ".mai" / "uploads"
        assert settings.upload_dir.is_dir()

        explicit_db = tmp_path / "custom" / "override.db"
        monkeypatch.setenv("MAI_DB_PATH", str(explicit_db))
        config.get_settings.cache_clear()
        settings_override = config.get_settings()
        assert settings_override.db_path == explicit_db
    finally:
        config.get_settings.cache_clear()
