"""UI Qt (offscreen) do redesign: tema, shell, biblioteca (grade/tabela), inspector e estados."""

from __future__ import annotations

import os

import pytest

pytest.importorskip("PySide6")
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PySide6.QtCore import QSize, Qt
from PySide6.QtGui import QColor, QImage, QPainter
from PySide6.QtWidgets import QApplication

from mai_qt import icons, theme
from mai_qt.widgets.main_window import _ROLE_NAV_BADGE


@pytest.fixture(scope="module")
def qapp():
    return QApplication.instance() or QApplication([])


def _seed(count: int) -> None:
    from mai.db import models
    from mai.db.session import session_scope

    with session_scope() as session:
        for i in range(count):
            work = models.Work(title=f"Livro {i:03d}", sort_title=f"livro_{i:03d}")
            session.add(work)
            session.flush()
            author = models.Author(name=f"Autora {i % 3}")
            session.add(author)
            session.flush()
            work.authors.append(author)
            edition = models.Edition(
                work_id=work.id,
                title=f"Livro {i:03d}" if i != 0 else "Marte Vermelho",
                format="EPUB" if i % 2 == 0 else "PDF",
                language="pt",
                pub_year=2000 + i,
                read_status="read" if i % 4 == 0 else "unread",
            )
            session.add(edition)
            session.flush()
            session.add(
                models.File(
                    edition_id=edition.id,
                    path=f"/tmp/mai-test-{i}.{'epub' if i % 2 == 0 else 'pdf'}",
                    ext="epub" if i % 2 == 0 else "pdf",
                    size_bytes=10,
                    sha256=f"{i:064x}",
                )
            )


@pytest.fixture()
def window(qapp, monkeypatch, tmp_path):
    from mai.core import config
    from mai.db import session as db_session
    from mai.db.init import apply_schema

    monkeypatch.setenv("MAI_API_URL", "http://127.0.0.1:9")
    monkeypatch.setenv("MAI_QT_REMOTE_COVERS", "0")
    monkeypatch.setenv("MAI_DB_PATH", str(tmp_path / "ui.db"))
    config.get_settings.cache_clear()
    db_session.reset_engine()
    apply_schema()
    _seed(12)

    from mai_qt.widgets.main_window import MainWindow

    win = MainWindow()
    win.set_backend_status(False, "http://127.0.0.1:9")
    win.resize(1400, 900)
    win.show()
    assert win.library_page.wait_idle()
    yield win
    win.close()
    db_session.reset_engine()
    config.get_settings.cache_clear()


# ---------------------------------------------------------------- tema
def test_tokens_follow_spec():
    k = theme.COLORS
    assert (k.background, k.sidebar, k.primary, k.accent, k.surface, k.text) == (
        "#F8F9F7",
        "#17292C",
        "#2F7469",
        "#D4AA73",
        "#FFFFFF",
        "#223136",
    )
    assert theme.SIDEBAR_COMPACT_WIDTH < theme.SIDEBAR_WIDTH
    assert set(theme.GRID_COVER_SIZES) == {"Pequena", "Média", "Grande"}


def test_apply_theme_editorial_and_opt_out(qapp):
    original_style = qapp.styleSheet()
    try:
        assert theme.apply_theme(qapp, "none") == "none"
        assert theme.apply_theme(qapp, "editorial") == "editorial"
        assert "#sidebar" in qapp.styleSheet()
        assert qapp.palette().color(qapp.palette().ColorRole.Window) == QColor(theme.COLORS.background)
        assert qapp.palette().color(qapp.palette().ColorRole.Highlight) == QColor(theme.COLORS.primary)
    finally:
        qapp.setStyleSheet(original_style)


def test_material_theme_is_opt_in_only():
    assert theme.is_material_theme("dark_teal.xml")
    assert not theme.is_material_theme("editorial")
    assert not theme.is_material_theme(None)


def test_font_fallbacks_always_resolve(qapp):
    assert theme.available_families(("Fonte Inexistente XYZ",)) == ["Fonte Inexistente XYZ"]
    assert theme.serif_font().families()
    assert theme.sans_font().pointSizeF() == theme.TYPE.base_pt


def test_all_icons_render(qapp):
    for name in icons.icon_names():
        pix = icons.make_icon(name, "#000000", "#FFFFFF").pixmap(20, 20)
        assert not pix.isNull()
        image = pix.toImage()
        assert any(image.pixelColor(x, y).alpha() > 0 for x in range(20) for y in range(20)), name


# ------------------------------------------------------------- navegação
def test_navigate_all_pages_and_indicators_only_for_real_state(window, qapp):
    titles = [window.nav_list.item(i).text() for i in range(window.nav_list.count())]
    assert titles[0] == "Biblioteca" and "Configurações" in titles
    for i in range(len(titles)):
        window.nav_list.setCurrentRow(i)
        qapp.processEvents()
        assert window.stack.currentWidget() is window.nav_items[i][1]
    # sem API → nenhum indicador inventado
    assert not window.task_indicator.isVisibleTo(window)
    assert all(window.nav_list.item(i).data(_ROLE_NAV_BADGE) in (None, 0) for i in range(window.nav_list.count()))
    window._apply_indicators(1, 2, 3)
    assert window.task_indicator.isVisibleTo(window)
    assert "3" in window.task_indicator.text()
    review_row = titles.index("Revisão")
    assert window.nav_list.item(review_row).data(_ROLE_NAV_BADGE) == 3
    window._apply_indicators(0, 0, 0)
    assert not window.task_indicator.isVisibleTo(window)
    assert window.nav_list.item(review_row).data(_ROLE_NAV_BADGE) in (None, 0)


def test_responsive_sidebar_and_inspector_collapse(window, qapp):
    window.resize(1400, 900)
    qapp.processEvents()
    assert not window.is_sidebar_compact()
    assert window.sidebar.width() == theme.SIDEBAR_WIDTH
    window.resize(1024, 768)
    qapp.processEvents()
    assert window.is_sidebar_compact()
    assert window.sidebar.width() == theme.SIDEBAR_COMPACT_WIDTH
    assert not window.collection_tree.isVisibleTo(window)
    # nenhum texto da navegação é perdido: continua acessível por tooltip
    assert window.nav_list.item(0).toolTip() == "Biblioteca"
    # o usuário pode expandir mesmo em tela estreita
    window.toggle_sidebar()
    assert not window.is_sidebar_compact()
    assert window.collection_tree.isVisibleTo(window)
    window.toggle_sidebar()
    assert window.is_sidebar_compact()

    assert window.inspector_stack.isVisibleTo(window)
    window.toggle_inspector()
    assert not window.inspector_stack.isVisibleTo(window)
    window.toggle_inspector()
    assert window.inspector_stack.isVisibleTo(window)
    # Configurações não usa inspector
    window.nav_list.setCurrentRow(window.nav_list.count() - 1)
    assert not window.inspector_stack.isVisibleTo(window)
    assert window.minimumSizeHint().width() <= 1024


# --------------------------------------------------------------- biblioteca
def test_grid_and_table_share_model_and_toggle(window):
    page = window.library_page
    assert page.view_mode() == "grid"
    assert page.view_stack.currentWidget() is page.grid
    assert page.model.rowCount() == 12
    assert page.grid.model() is page.table.model()  # virtualizada: um modelo, sem widgets por item
    page._set_view_mode("list")
    assert page.view_stack.currentWidget() is page.table
    assert page.view_list_btn.isChecked() and not page.view_grid_btn.isChecked()
    page._set_view_mode("grid")
    assert page.view_stack.currentWidget() is page.grid


def test_single_and_multi_selection_sync_and_inspector(window, qapp):
    page = window.library_page
    first = page.model.book_at(0)
    assert page.select_edition(first.edition_id)
    qapp.processEvents()
    assert page.selected_edition_ids() == [first.edition_id]
    assert window.current_detail is not None and window.current_detail.edition_id == first.edition_id
    assert window.detail_panel.header_title.text() == first.title
    assert window.detail_panel.pages.currentWidget() is window.detail_panel.content_page
    assert window.action_read.isEnabled()

    # seleção múltipla pela grade espelha na tabela e mostra resumo no inspector
    sel = page.grid.selectionModel()
    sel.clearSelection()
    for row in (1, 2, 5):
        sel.select(page.model.index(row, 0), sel.SelectionFlag.Select)
    qapp.processEvents()
    assert len(page.selected_edition_ids()) == 3
    assert sorted(page.selected_rows()) == [1, 2, 5]
    assert window.current_detail is None
    assert window.detail_panel.pages.currentWidget() is window.detail_panel.empty_page
    assert "3 livros" in window.detail_panel.empty_title.text()
    assert window.action_bulk_edit.isEnabled()

    page.clear_selection()
    qapp.processEvents()
    assert page.selected_edition_ids() == []
    assert window.detail_panel.empty_title.text() == "Nenhum livro selecionado"


def test_search_filters_without_blocking_and_clear(window, qapp):
    page = window.library_page
    window.search_edit.setText("Marte")
    assert page._search_timer.isActive()  # debounce: não consulta a cada tecla
    page._search_timer.timeout.emit()
    assert page.wait_idle()
    assert [b.title for b in page.model.rows()] == ["Marte Vermelho"]
    assert window.library_page.title_label.text() == "Resultados da busca"

    window.search_edit.setText("inexistente-xyz")
    page._search_timer.timeout.emit()
    assert page.wait_idle()
    assert page.model.rowCount() == 0
    assert page.state.kind == "no_results"
    assert page.view_stack.currentWidget() is page.state

    page.state._buttons[0].click()  # Limpar busca e filtros
    assert page.wait_idle()
    assert window.search_edit.text() == ""
    assert page.model.rowCount() == 12
    assert page.view_stack.currentWidget() is page.grid


def test_refresh_runs_in_background_and_reports_loading(window):
    page = window.library_page
    page.refresh()
    assert page.is_loading()  # a UI não esperou a consulta
    assert page.wait_idle()
    assert page.last_load_ms >= 0


def test_read_status_and_format_filters(window):
    page = window.library_page
    window._on_reading_clicked(window.reading_list.item(1))  # Lidos
    assert page.wait_idle()
    assert page.read_status == "read"
    assert page.model.rowCount() == 3  # i = 0, 4, 8
    assert page.title_label.text() == "Biblioteca · Lidos"
    window._on_reading_clicked(window.reading_list.item(1))  # clicar de novo remove o filtro
    assert page.wait_idle()
    assert page.read_status is None and page.model.rowCount() == 12

    page.set_format_filter("pdf")
    assert page.wait_idle()
    assert {b.fmt.lower() for b in page.model.rows()} == {"pdf"}
    assert page.model.rowCount() == 6
    page.set_format_filter(None)
    assert page.wait_idle()
    assert page.model.rowCount() == 12


def test_sort_combo_and_header_keep_order_after_refresh(window):
    page = window.library_page
    page.sort_combo.setCurrentIndex(2)  # Título Z–A
    titles = [b.title for b in page.model.rows()]
    assert titles == sorted(titles, key=str.casefold, reverse=True)
    page.refresh()
    assert page.wait_idle()
    assert [b.title for b in page.model.rows()] == titles  # ordenação preservada


def test_selection_survives_refresh(window, qapp):
    page = window.library_page
    target = page.model.book_at(3).edition_id
    page.select_edition(target)
    page.refresh()
    assert page.wait_idle()
    qapp.processEvents()
    assert page.selected_edition_ids() == [target]


def test_empty_library_state(qapp, monkeypatch, tmp_path):
    from mai.core import config
    from mai.db import session as db_session
    from mai.db.init import apply_schema

    monkeypatch.setenv("MAI_DB_PATH", str(tmp_path / "empty.db"))
    monkeypatch.setenv("MAI_QT_REMOTE_COVERS", "0")
    config.get_settings.cache_clear()
    db_session.reset_engine()
    apply_schema()
    from mai_qt.services import LibraryService
    from mai_qt.widgets.library_page import LibraryPage

    page = LibraryPage(LibraryService())
    assert page.wait_idle()
    assert page.state.kind == "empty"
    assert page.view_stack.currentWidget() is page.state
    assert len(page.state._buttons) == 3  # importar / scan / watcher continuam acessíveis
    page.deleteLater()
    db_session.reset_engine()
    config.get_settings.cache_clear()


def test_error_state_and_retry(qapp, monkeypatch):
    from mai_qt.widgets.library_page import LibraryPage

    class Broken:
        calls = 0

        def list_books(self, **_kwargs):
            Broken.calls += 1
            if Broken.calls == 1:
                raise RuntimeError("banco indisponível")
            return []

    page = LibraryPage(Broken())  # type: ignore[arg-type]
    assert page.wait_idle()
    assert page.state.kind == "error"
    assert "banco indisponível" in page.state.body.text()
    page.state._buttons[0].click()  # Tentar novamente
    assert page.wait_idle()
    assert page.state.kind == "empty"
    page.deleteLater()


# -------------------------------------------------------------------- capas
def test_cover_fallback_is_local_and_stable(qapp):
    from mai_qt.widgets.covers import fallback_pixmap, shared_cover_store

    a = fallback_pixmap(QSize(120, 180), "Dom Casmurro", "Machado de Assis", "epub")
    b = fallback_pixmap(QSize(120, 180), "Dom Casmurro", "Machado de Assis", "epub")
    assert a.size() == QSize(120, 180)
    assert a.toImage() == b.toImage()  # cor por título é determinística
    store = shared_cover_store()
    assert store.request(None) is None


def test_remote_covers_can_be_disabled_and_local_cover_loads(qapp, monkeypatch, tmp_path):
    from mai_qt.widgets.covers import CoverStore

    monkeypatch.setenv("MAI_QT_REMOTE_COVERS", "0")
    store = CoverStore()
    assert store.request("https://exemplo.invalid/capa.jpg") is None
    assert store.requests == 0  # nenhuma requisição de rede disparada

    img = QImage(60, 90, QImage.Format.Format_RGB32)
    img.fill(QColor("#2F7469"))
    painter = QPainter(img)
    painter.end()
    path = tmp_path / "capa.png"
    assert img.save(str(path))
    assert store.request(str(path)) is None  # primeiro pedido é assíncrono
    store.wait()
    for _ in range(50):
        qapp.processEvents()
        if store.peek(str(path)) is not None:
            break
    assert store.peek(str(path)) is not None
    # arquivo inexistente falha uma vez e não repete
    assert store.request(str(tmp_path / "nao-existe.png")) is None
    store.wait()
    qapp.processEvents()
    before = store.requests
    store.request(str(tmp_path / "nao-existe.png"))
    assert store.requests == before


def test_grid_with_missing_covers_paints_without_error(window, qapp):
    page = window.library_page
    page.resize(900, 600)
    pix = page.grid.grab()
    assert not pix.isNull()
    assert page.grid_delegate.cell_size().width() > page.grid_delegate.cover.width()


def test_backend_label_reflects_state(window):
    assert "offline" in window._backend_label.text()
    assert Qt.AlignmentFlag.AlignCenter is not None


def test_fts_syntax_error_in_query_falls_back_to_literal_terms(window):
    from mai_qt.widgets.library_page import quote_fts_query

    assert quote_fts_query('a-b "c') == '"a-b" """c"'
    page = window.library_page
    window.search_edit.setText("Livro-003")  # '-' é sintaxe inválida no FTS5 cru
    page._search_timer.timeout.emit()
    assert page.wait_idle()
    assert page.last_error is None
    assert page.state.kind != "error"


def test_cover_store_blocks_ssrf_oversize_non_image_and_loads_valid_http(qapp, monkeypatch):
    import socket

    import httpx

    from mai_qt.widgets.covers import CoverStore

    monkeypatch.setenv("MAI_QT_REMOTE_COVERS", "1")

    def fake_getaddrinfo(host, port, *_args, **_kwargs):
        mapping = {
            "127.0.0.1": "127.0.0.1",
            "localhost": "127.0.0.1",
            "169.254.169.254": "169.254.169.254",
            "public.example": "93.184.216.34",
        }
        ip = mapping.get(host)
        if not ip:
            raise OSError("host desconhecido")
        return [(socket.AF_INET, socket.SOCK_STREAM, 6, "", (ip, int(port or 80)))]

    monkeypatch.setattr(socket, "getaddrinfo", fake_getaddrinfo)

    img = QImage(20, 30, QImage.Format.Format_RGB32)
    img.fill(QColor("#2F7469"))
    from PySide6.QtCore import QBuffer, QIODevice

    buf = QBuffer()
    buf.open(QIODevice.OpenModeFlag.WriteOnly)
    assert img.save(buf, "PNG")
    png_bytes = bytes(buf.data())

    def handler(request: httpx.Request) -> httpx.Response:
        if request.url.host in {"127.0.0.1", "localhost", "169.254.169.254"}:
            raise AssertionError(f"SSRF não bloqueado para {request.url}")
        if request.url.path == "/redirect-private":
            return httpx.Response(302, headers={"Location": "http://127.0.0.1/secret.png"})
        if request.url.path == "/too-big-header":
            return httpx.Response(200, headers={"Content-Type": "image/png", "Content-Length": str(6 * 1024 * 1024)}, content=b"x")
        if request.url.path == "/too-big-stream":
            return httpx.Response(200, headers={"Content-Type": "image/png"}, content=b"a" * (5 * 1024 * 1024 + 1))
        if request.url.path == "/not-image":
            return httpx.Response(200, headers={"Content-Type": "text/html"}, content=b"<html></html>")
        if request.url.path == "/ok.png":
            return httpx.Response(200, headers={"Content-Type": "image/png"}, content=png_bytes)
        return httpx.Response(404)

    transport = httpx.MockTransport(handler)
    real_stream = httpx.stream

    def patched_stream(method: str, url: str, **kwargs):
        client = httpx.Client(transport=transport, follow_redirects=kwargs.pop("follow_redirects", False))
        cm = client.stream(method, url, **kwargs)

        class _Wrapper:
            def __enter__(self):
                return cm.__enter__()

            def __exit__(self, *exc):
                try:
                    return cm.__exit__(*exc)
                finally:
                    client.close()

        return _Wrapper()

    assert real_stream is not None
    monkeypatch.setattr(httpx, "stream", patched_stream)

    store = CoverStore()
    blocked_urls = [
        "http://127.0.0.1/a.png",
        "http://localhost/a.png",
        "http://169.254.169.254/latest/meta-data/",
        "ftp://public.example/a.png",
        "https://public.example/redirect-private",
        "https://public.example/too-big-header",
        "https://public.example/too-big-stream",
        "https://public.example/not-image",
    ]
    for url in blocked_urls:
        store.request(url)
    store.wait()
    qapp.processEvents()
    for url in blocked_urls:
        assert store.peek(url) is None, url

    ok_url = "https://public.example/ok.png"
    store.request(ok_url)
    store.wait()
    for _ in range(50):
        qapp.processEvents()
        if store.peek(ok_url) is not None:
            break
    assert store.peek(ok_url) is not None


def test_library_page_destruction_disconnects_cover_ready(qapp, monkeypatch, tmp_path):
    from mai.core import config
    from mai.db import session as db_session
    from mai.db.init import apply_schema
    from mai_qt.services import LibraryService
    from mai_qt.widgets.covers import shared_cover_store
    from mai_qt.widgets.library_page import LibraryPage

    monkeypatch.setenv("MAI_DB_PATH", str(tmp_path / "destroy.db"))
    monkeypatch.setenv("MAI_QT_REMOTE_COVERS", "0")
    config.get_settings.cache_clear()
    db_session.reset_engine()
    apply_schema()

    page = LibraryPage(LibraryService())
    assert page.wait_idle()
    page.shutdown()
    page.deleteLater()
    qapp.processEvents()
    # Não deve lançar RuntimeError após destruição do receptor
    shared_cover_store().cover_ready.emit("https://public.example/after-destroy.png")
    qapp.processEvents()
    db_session.reset_engine()
    config.get_settings.cache_clear()


def test_backend_probe_updates_indicators(window, qapp, monkeypatch):
    from mai_qt.widgets import main_window as mw

    class FakeClient:
        def __init__(self, base_url: str, timeout: float = 2.5) -> None:
            self.base_url = base_url
            self.timeout = timeout

        def fetch_tasks(self, limit: int = 1) -> dict:
            return {"pending": 2, "running": 1}

        def fetch_review_queue(self) -> dict:
            return {"total": 4}

    monkeypatch.setattr(mw, "BackendClient", FakeClient)
    window.set_backend_status(True, "http://127.0.0.1:9")
    assert window._probe_pool.waitForDone(3000)
    qapp.processEvents()
    assert window.task_indicator.isVisibleTo(window)
    assert "3" in window.task_indicator.text()
    titles = [window.nav_list.item(i).text() for i in range(window.nav_list.count())]
    assert window.nav_list.item(titles.index("Revisão")).data(_ROLE_NAV_BADGE) == 4
    window._probe_timer.stop()


def test_shortcuts_f2_ctrl_i_ctrl_1_2_ctrl_e_and_delete(window, qapp, monkeypatch):
    from PySide6.QtGui import QShortcut
    from PySide6.QtWidgets import QMessageBox

    page = window.library_page
    first = page.model.book_at(0)
    assert page.select_edition(first.edition_id)
    qapp.processEvents()

    shortcuts = {s.key().toString(): s for s in window.findChildren(QShortcut)}

    # Ctrl+I recolhe e reabre o inspector
    assert window.inspector_stack.isVisibleTo(window)
    shortcuts["Ctrl+I"].activated.emit()
    qapp.processEvents()
    assert window._inspector_user_hidden
    assert not window.inspector_stack.isVisibleTo(window)

    # F2 com inspector recolhido reabre o inspector antes de focar o título
    window.shortcut_edit_grid.activated.emit()
    qapp.processEvents()
    assert not window._inspector_user_hidden
    assert window.inspector_stack.isVisibleTo(window)

    # Ctrl+2 / Ctrl+1 alternam tabela e grade
    shortcuts["Ctrl+2"].activated.emit()
    assert page.view_mode() == "list"
    shortcuts["Ctrl+1"].activated.emit()
    assert page.view_mode() == "grid"

    # Ctrl+E dispara edição em lote
    from PySide6.QtWidgets import QDialog

    from mai_qt.widgets import main_window as mw

    bulk_calls: list[int] = []
    monkeypatch.setattr(
        mw._BulkEditDialog,
        "exec",
        lambda self: (bulk_calls.append(1), QDialog.DialogCode.Rejected)[1],
    )
    window.shortcut_bulk_edit_grid.activated.emit()
    assert bulk_calls == [1]

    # Delete exclui o item selecionado mediante confirmação mockada
    monkeypatch.setattr(QMessageBox, "question", lambda *a, **k: QMessageBox.StandardButton.Yes)
    monkeypatch.setattr(QMessageBox, "information", lambda *a, **k: None)
    window.shortcut_delete_grid.activated.emit()
    assert page.wait_idle()
    assert page.model.rowCount() == 11


def test_service_list_books_fmt_and_extra_column_sort_clears_combo(window):
    from mai_qt.services import LibraryService

    pdfs = LibraryService().list_books(fmt="pdf", limit=3)
    assert len(pdfs) == 3
    assert all((b.fmt or "").lower() == "pdf" for b in pdfs)

    page = window.library_page
    page.table.sortByColumn(3, Qt.SortOrder.AscendingOrder)  # coluna Páginas (fora de SORT_OPTIONS)
    assert page.sort_combo.currentIndex() == -1
