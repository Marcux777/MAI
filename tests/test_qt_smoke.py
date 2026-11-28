"""Fumaça da UI Qt (offscreen): abre a janela, percorre todas as páginas e lê o banco."""

from __future__ import annotations

import os

import pytest

pytest.importorskip("PySide6")
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PySide6.QtWidgets import QApplication

from mai_qt.backend_runner import ManagedBackend, autostart_enabled


@pytest.fixture(scope="module")
def qapp():
    return QApplication.instance() or QApplication([])


def test_main_window_navigates_all_pages(qapp, monkeypatch, tmp_path):
    monkeypatch.setenv("MAI_API_URL", "http://127.0.0.1:9")  # nada escuta aqui
    from mai.core import config
    from mai.db import session as db_session
    from mai.db.init import apply_schema

    config.get_settings.cache_clear()
    monkeypatch.setenv("MAI_DB_PATH", str(tmp_path / "ui.db"))
    config.get_settings.cache_clear()
    if hasattr(db_session, "reset_engine"):
        db_session.reset_engine()
    apply_schema()

    from mai_qt.widgets.main_window import MainWindow

    win = MainWindow()
    win.set_backend_status(False, "http://127.0.0.1:9")
    win.show()
    titles = [win.nav_list.item(i).text() for i in range(win.nav_list.count())]
    assert titles == ["Biblioteca", "Importar", "Organizador", "Revisão", "Tarefas", "Métricas", "Configurações"]
    # todas as ferramentas visíveis sem rolagem
    assert win.nav_list.height() >= win.nav_list.sizeHintForRow(0) * len(titles)
    for i in range(len(titles)):
        win.nav_list.setCurrentRow(i)
        qapp.processEvents()
    assert "offline" in win._backend_label.text()
    win.close()


def test_managed_backend_does_not_start_for_remote_host(monkeypatch):
    monkeypatch.setenv("MAI_QT_AUTOSTART_API", "1")
    assert autostart_enabled()
    backend = ManagedBackend("http://192.0.2.1:8000")
    assert backend.ensure(wait_seconds=0.1) is False
    assert backend.process is None


def test_managed_backend_respects_opt_out(monkeypatch):
    monkeypatch.setenv("MAI_QT_AUTOSTART_API", "0")
    backend = ManagedBackend("http://127.0.0.1:9")
    assert backend.ensure(wait_seconds=0.1) is False
    assert backend.process is None


def test_managed_backend_starts_and_stops_api(monkeypatch, tmp_path):
    import socket
    import subprocess

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    monkeypatch.setenv("MAI_DB_PATH", str(tmp_path / "data" / "api.db"))
    monkeypatch.setenv("MAI_QT_AUTOSTART_API", "1")
    from mai.core import config

    config.get_settings.cache_clear()
    backend = ManagedBackend(f"http://127.0.0.1:{port}")
    try:
        assert backend.ensure(wait_seconds=30) is True
        assert backend.started_by_us
        proc = backend.process
        assert proc is not None and proc.poll() is None
        # stderr/stdout vão para arquivo, nunca para um PIPE sem leitor
        assert proc.stderr is None and proc.stdout is None
        assert (tmp_path / "data" / "api.log").exists()
    finally:
        backend.stop()
        config.get_settings.cache_clear()
    assert proc.poll() is not None
    assert isinstance(proc, subprocess.Popen)
