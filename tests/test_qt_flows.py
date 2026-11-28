"""Fluxos ponta a ponta da UI Qt (offscreen) com banco temporário: editar, ler e importar."""

from __future__ import annotations

import os
import shutil
import socket
import time
from pathlib import Path

import pytest

pytest.importorskip("PySide6")
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PySide6.QtWidgets import QApplication, QMessageBox

from mai_qt.backend_runner import ManagedBackend

BETA_PACK = Path(__file__).resolve().parent.parent / "beta_pack"


@pytest.fixture(scope="module")
def qapp():
    return QApplication.instance() or QApplication([])


@pytest.fixture()
def env_db(monkeypatch, tmp_path):
    from mai.core import config
    from mai.db import session as db_session
    from mai.db.init import apply_schema

    monkeypatch.setenv("MAI_DB_PATH", str(tmp_path / "flow.db"))
    monkeypatch.setenv("MAI_UPLOAD_DIR", str(tmp_path / "uploads"))
    monkeypatch.setenv("MAI_QT_REMOTE_COVERS", "0")
    config.get_settings.cache_clear()
    db_session.reset_engine()
    apply_schema()
    yield tmp_path
    db_session.reset_engine()
    config.get_settings.cache_clear()


def _make_pdf(path: Path, title: str) -> None:
    import fitz  # PyMuPDF

    doc = fitz.open()
    page = doc.new_page()
    page.insert_text((72, 72), title)
    doc.set_metadata({"title": title})
    doc.save(str(path))
    doc.close()


def _seed_with_file(pdf: Path) -> int:
    from mai.db import models
    from mai.db.session import session_scope

    with session_scope() as session:
        work = models.Work(title="Obra Teste", sort_title="obra_teste")
        session.add(work)
        session.flush()
        edition = models.Edition(work_id=work.id, title="Obra Teste", format="PDF", language="pt")
        session.add(edition)
        session.flush()
        session.add(
            models.File(edition_id=edition.id, path=str(pdf), ext="pdf", size_bytes=pdf.stat().st_size, sha256="ab" * 32)
        )
        return int(edition.id)


def test_edit_metadata_and_save_then_open_reader(qapp, env_db):
    pdf = env_db / "livro.pdf"
    _make_pdf(pdf, "Obra Teste")
    edition_id = _seed_with_file(pdf)

    from mai_qt.widgets.main_window import MainWindow

    win = MainWindow()
    win.set_backend_status(False, "http://127.0.0.1:9")
    win.show()
    page = win.library_page
    assert page.wait_idle()
    assert page.select_edition(edition_id)
    qapp.processEvents()
    panel = win.detail_panel
    assert panel.header_title.text() == "Obra Teste"
    assert panel.location_label.text()  # localização real do arquivo
    assert str(pdf) in panel.location_label.toolTip()

    # editar e salvar
    panel.title_edit.setText("Obra Teste (revisada)")
    panel.tags_edit.setText("ficção, teste")
    panel.year_edit.setText("1999")
    panel.save_btn.click()
    assert page.wait_idle()
    qapp.processEvents()
    from mai_qt.services import LibraryService

    saved = LibraryService().get_detail(edition_id)
    assert saved.title == "Obra Teste (revisada)"
    assert sorted(saved.tags) == ["ficção", "teste"]
    assert saved.year == 1999
    assert page.model.book_at(0).title == "Obra Teste (revisada)"
    assert panel.header_title.text() == "Obra Teste (revisada)"  # inspector atualizado após salvar
    assert page.selected_edition_ids() == [edition_id]  # seleção preservada

    # abrir/ler: leitor integrado carrega o PDF real
    win._open_reader_current()
    reader = panel.preview_tab._reader_dialog
    assert reader is not None and reader.isVisible()
    assert reader.title_label.text() == "livro.pdf"
    from PySide6.QtPdf import QPdfDocument

    assert reader.pdf_doc.status() == QPdfDocument.Status.Ready
    reader.close()
    win.close()


def test_double_click_opens_reader(qapp, env_db, monkeypatch):
    pdf = env_db / "livro2.pdf"
    _make_pdf(pdf, "Outro")
    edition_id = _seed_with_file(pdf)
    from mai_qt.widgets.main_window import MainWindow

    win = MainWindow()
    win.set_backend_status(False, "http://127.0.0.1:9")
    assert win.library_page.wait_idle()
    opened: list[int] = []
    monkeypatch.setattr(win, "_open_reader_current", lambda: opened.append(1))
    win.library_page.open_requested.emit(edition_id)
    assert opened == [1]
    assert win.library_page.selected_edition_ids() == [edition_id]
    win.close()


def _free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


@pytest.mark.skipif(not BETA_PACK.exists(), reason="beta_pack sintético ausente")
def test_import_upload_through_panel_with_local_api(qapp, env_db, monkeypatch):
    from mai.core import config

    port = _free_port()
    url = f"http://127.0.0.1:{port}"
    monkeypatch.setenv("MAI_API_URL", url)
    monkeypatch.setenv("MAI_QT_AUTOSTART_API", "1")
    monkeypatch.setenv("MAI_DISABLE_WATCHER", "1")
    config.get_settings.cache_clear()
    sample = next(p for p in sorted(BETA_PACK.iterdir()) if p.suffix.lower() in {".epub", ".pdf"})
    copy = env_db / sample.name
    shutil.copy(sample, copy)  # nunca envia o arquivo original

    backend = ManagedBackend(url)
    try:
        assert backend.ensure(wait_seconds=40)
        from mai_qt.widgets.main_window import MainWindow

        win = MainWindow()
        win.set_backend_status(True, url, backend.started_by_us)
        win.show()
        assert win.library_page.wait_idle()
        assert win.library_page.model.rowCount() == 0
        assert win.library_page.state.kind == "empty"

        monkeypatch.setattr(QMessageBox, "information", lambda *a, **k: None)
        done: list[tuple[int, int]] = []
        win.import_page.upload_finished.connect(lambda ok, failed: done.append((ok, failed)))  # type: ignore[attr-defined]
        win.import_page.upload_files([str(copy)])
        deadline = time.time() + 40
        while not done and time.time() < deadline:
            qapp.processEvents()
            time.sleep(0.02)
        assert done and done[0][0] == 1, f"upload não concluiu: {done} / log={win.import_page.log.toPlainText()}"
        assert win.library_page.wait_idle()
        for _ in range(100):
            qapp.processEvents()
            time.sleep(0.01)
        assert win.library_page.wait_idle()
        assert win.library_page.model.rowCount() == 1
        assert win.library_page.selected_edition_ids()  # livro importado fica selecionado
        assert sample.exists() and sample.stat().st_size > 0  # original intacto
        win.close()
    finally:
        backend.stop()
        config.get_settings.cache_clear()


def test_import_scan_through_panel_with_local_api(qapp, env_db, monkeypatch):
    from mai.core import config

    port = _free_port()
    url = f"http://127.0.0.1:{port}"
    monkeypatch.setenv("MAI_API_URL", url)
    monkeypatch.setenv("MAI_QT_AUTOSTART_API", "1")
    monkeypatch.setenv("MAI_DISABLE_WATCHER", "1")
    config.get_settings.cache_clear()

    scan_dir = env_db / "scan_inbox"
    scan_dir.mkdir()
    _make_pdf(scan_dir / "escaneado.pdf", "Livro Escaneado")

    backend = ManagedBackend(url)
    try:
        assert backend.ensure(wait_seconds=40)
        from mai_qt.widgets.main_window import MainWindow

        win = MainWindow()
        win.set_backend_status(True, url, backend.started_by_us)
        win.show()
        assert win.library_page.wait_idle()
        assert win.library_page.model.rowCount() == 0

        win.import_page.paths_input.setText(str(scan_dir))
        win.import_page.run_scan()
        log_text = win.import_page.log.toPlainText()
        assert "Scan enfileirado" in log_text or "Scan agendado" in log_text

        deadline = time.time() + 40
        while time.time() < deadline:
            win.library_page.refresh()
            win.library_page.wait_idle()
            qapp.processEvents()
            if win.library_page.model.rowCount() >= 1:
                break
            time.sleep(0.1)
        assert win.library_page.model.rowCount() == 1
        assert win.library_page.model.book_at(0).title == "Livro Escaneado"
        win.close()
    finally:
        backend.stop()
        config.get_settings.cache_clear()
