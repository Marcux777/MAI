from __future__ import annotations

import os
from pathlib import Path

from PySide6.QtCore import QEvent, QModelIndex, QObject, QRect, QRunnable, QThreadPool, QTimer, QUrl, Qt, QSize, Signal, Slot
from PySide6.QtGui import QAction, QColor, QCursor, QIcon, QFontMetrics, QKeySequence, QPainter, QShortcut
from PySide6.QtWidgets import (
    QApplication,
    QAbstractItemView,
    QCheckBox,
    QDialog,
    QDialogButtonBox,
    QFrame,
    QFormLayout,
    QHBoxLayout,
    QLabel,
    QListWidget,
    QListWidgetItem,
    QMainWindow,
    QComboBox,
    QLineEdit,
    QPushButton,
    QStyledItemDelegate,
    QStyleOptionViewItem,
    QToolButton,
    QStackedWidget,
    QMessageBox,
    QToolBar,
    QSplitter,
    QVBoxLayout,
    QStyle,
    QWidget,
)

from ..services import BackendClient, CollectionService, EditionDetail, LibraryService
from ..widgets.library_page import LibraryPage
from ..widgets.detail_panel import DetailPanel
from ..widgets.collection_tree import CollectionTree
from ..widgets.organizer_panel import OrganizerPanel
from ..widgets.review_page import ReviewPage
from ..widgets.import_panel import ImportPanel
from ..widgets.metrics_page import MetricsPage
from ..widgets.tasks_page import TasksPage
from ..widgets.settings_page import SettingsPage

from ..icons import make_icon
from ..theme import (
    COLORS,
    COMPACT_BREAKPOINT,
    INSPECTOR_WIDTH,
    SIDEBAR_COMPACT_WIDTH,
    SIDEBAR_WIDTH,
    TYPE,
    sans_font,
    serif_font,
)

_SUPPORTED_DROP_EXTENSIONS = {".pdf", ".epub", ".mobi", ".azw", ".azw3"}


class _DropOverlay(QWidget):
    def __init__(self, window: "MainWindow") -> None:
        super().__init__(window)
        self._window = window
        self.setVisible(False)
        self.setAcceptDrops(True)
        self._label = QLabel("Solte o arquivo para importar")
        self._label.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self._label.setStyleSheet("color: white; font-size: 18pt; font-weight: 600;")
        layout = QVBoxLayout(self)
        layout.setContentsMargins(24, 24, 24, 24)
        layout.addStretch(1)
        layout.addWidget(self._label)
        layout.addStretch(1)
        self.setStyleSheet(
            "background-color: rgba(23, 41, 44, 205);"
            f"border: 3px dashed {COLORS.accent};"
            "border-radius: 10px;"
        )

    def set_count(self, count: int) -> None:
        if count <= 1:
            self._label.setText("Solte o arquivo para importar")
        else:
            self._label.setText(f"Solte {count} arquivos para importar")

    def dragEnterEvent(self, event) -> None:  # pragma: no cover - GUI
        if self._window._accept_drag_event(event):
            return
        event.ignore()

    def dragMoveEvent(self, event) -> None:  # pragma: no cover - GUI
        if self._window._accept_drag_event(event):
            return
        event.ignore()

    def dropEvent(self, event) -> None:  # pragma: no cover - GUI
        if self._window._handle_drop_event(event):
            return
        event.ignore()

    def dragLeaveEvent(self, event) -> None:  # pragma: no cover - GUI
        self._window._hide_drop_overlay()
        event.accept()


class _GlobalFileDropFilter(QObject):
    def __init__(self, window: "MainWindow") -> None:
        super().__init__(window)
        self._window = window

    def eventFilter(self, obj: QObject, event: QEvent) -> bool:  # pragma: no cover - GUI
        if event.type() not in {
            QEvent.Type.DragEnter,
            QEvent.Type.DragMove,
            QEvent.Type.DragLeave,
            QEvent.Type.Drop,
        }:
            return False

        target = QApplication.widgetAt(QCursor.pos())
        if target is None and isinstance(obj, QWidget):
            target = obj
        if target is None or target.window() is not self._window:
            return False

        if hasattr(self._window, "_drop_overlay") and target is self._window._drop_overlay:
            return False

        if event.type() in {QEvent.Type.DragEnter, QEvent.Type.DragMove}:
            return self._window._accept_drag_event(event)

        if event.type() == QEvent.Type.DragLeave:
            self._window._hide_drop_overlay()
            return False

        if event.type() == QEvent.Type.Drop:
            return self._window._handle_drop_event(event)

        return False


class _BulkEditDialog(QDialog):
    def __init__(self, count: int, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setWindowTitle("Editar em lote")
        self.setModal(True)

        layout = QVBoxLayout(self)
        info = QLabel(f"Aplicar em {count} item(ns) selecionado(s).")
        info.setWordWrap(True)
        layout.addWidget(info)

        form = QFormLayout()
        self.tags_edit = QLineEdit()
        self.tags_edit.setPlaceholderText("Ex: Ficção, Suspense (vazio = manter)")
        self.merge_tags = QCheckBox("Mesclar com tags existentes")
        self.merge_tags.setChecked(True)
        form.addRow("Tags", self.tags_edit)
        form.addRow("", self.merge_tags)

        self.read_status_combo = QComboBox()
        self.read_status_combo.addItem("Manter", None)
        self.read_status_combo.addItem("Não lido", "unread")
        self.read_status_combo.addItem("Lido", "read")
        form.addRow("Status leitura", self.read_status_combo)

        self.rating_combo = QComboBox()
        self.rating_combo.addItem("Manter", ("keep", None))
        self.rating_combo.addItem("Sem nota", ("set", None))
        for value in range(0, 6):
            self.rating_combo.addItem(str(value), ("set", float(value)))
        form.addRow("Nota", self.rating_combo)

        layout.addLayout(form)

        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self.accept)  # type: ignore[attr-defined]
        buttons.rejected.connect(self.reject)  # type: ignore[attr-defined]
        layout.addWidget(buttons)


class _InspectorContext(QWidget):
    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        layout = QVBoxLayout(self)
        self.setObjectName("inspector")
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        layout.setContentsMargins(18, 18, 18, 18)
        self.title = QLabel("Contexto")
        self.title.setFont(serif_font(TYPE.title_pt, bold=True))
        self.body = QLabel("")
        self.body.setObjectName("inspectorMuted")
        self.body.setWordWrap(True)
        layout.addWidget(self.title)
        layout.addWidget(self.body)
        layout.addStretch(1)

    def set_content(self, title: str, body: str) -> None:
        self.title.setText(title)
        self.body.setText(body)


_ROLE_NAV_ICON = Qt.ItemDataRole.UserRole + 3
_ROLE_NAV_BADGE = Qt.ItemDataRole.UserRole + 2


class _NavDelegate(QStyledItemDelegate):
    """Item de navegação da sidebar: ícone, rótulo e selo de pendências reais."""

    def __init__(self, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self.compact = False

    def sizeHint(self, option: QStyleOptionViewItem, index: QModelIndex) -> QSize:  # type: ignore[override]
        return QSize(SIDEBAR_COMPACT_WIDTH if self.compact else 160, 38)

    def paint(self, painter: QPainter, option: QStyleOptionViewItem, index: QModelIndex) -> None:  # type: ignore[override]
        painter.save()
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        selected = bool(option.state & QStyle.StateFlag.State_Selected)
        hover = bool(option.state & QStyle.StateFlag.State_MouseOver)
        rect = option.rect.adjusted(2, 1, -2, -1)
        if selected or hover:
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(QColor(COLORS.sidebar_selected if selected else COLORS.sidebar_hover))
            painter.drawRoundedRect(rect, 6, 6)
        if selected:
            painter.setBrush(QColor(COLORS.accent))
            painter.drawRoundedRect(QRect(rect.left(), rect.top() + 8, 3, rect.height() - 16), 1.5, 1.5)
        icon = index.data(Qt.ItemDataRole.DecorationRole)
        icon_size = 20
        if self.compact:
            icon_rect = QRect(rect.left() + (rect.width() - icon_size) // 2, rect.center().y() - icon_size // 2, icon_size, icon_size)
        else:
            icon_rect = QRect(rect.left() + 12, rect.center().y() - icon_size // 2, icon_size, icon_size)
        if icon is not None:
            mode = QIcon.Mode.Selected if selected else QIcon.Mode.Normal
            icon.paint(painter, icon_rect, Qt.AlignmentFlag.AlignCenter, mode)
        badge = index.data(_ROLE_NAV_BADGE)
        if not self.compact:
            font = sans_font(TYPE.base_pt, bold=selected)
            painter.setFont(font)
            painter.setPen(QColor("#FFFFFF" if selected else COLORS.sidebar_text))
            text_rect = QRect(icon_rect.right() + 10, rect.top(), rect.right() - icon_rect.right() - 50, rect.height())
            text = QFontMetrics(font).elidedText(str(index.data() or ""), Qt.TextElideMode.ElideRight, text_rect.width())
            painter.drawText(text_rect, int(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignLeft), text)
        if badge:
            label = str(badge) if int(badge) < 100 else "99+"
            small = sans_font(TYPE.small_pt - 1, bold=True)
            painter.setFont(small)
            w = max(18, QFontMetrics(small).horizontalAdvance(label) + 10)
            if self.compact:
                chip = QRect(rect.right() - w + 2, rect.top() + 2, w, 16)
            else:
                chip = QRect(rect.right() - w - 8, rect.center().y() - 8, w, 16)
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(QColor(COLORS.accent))
            painter.drawRoundedRect(chip, 8, 8)
            painter.setPen(QColor(COLORS.sidebar))
            painter.drawText(chip, int(Qt.AlignmentFlag.AlignCenter), label)
        painter.restore()


class _ProbeSignals(QObject):
    done = Signal(dict)
    failed = Signal(str)


class _BackendProbe(QRunnable):
    """Consulta rápida (thread) de tarefas e fila de revisão para os indicadores do shell."""

    def __init__(self, base_url: str) -> None:
        super().__init__()
        self.base_url = base_url
        self.signals = _ProbeSignals()

    @Slot()
    def run(self) -> None:  # pragma: no cover - roda no threadpool
        try:
            client = BackendClient(base_url=self.base_url, timeout=2.5)
            tasks = client.fetch_tasks(limit=1)
            review = client.fetch_review_queue()
        except Exception as exc:  # noqa: BLE001 - qualquer falha vira "API indisponível"
            self.signals.failed.emit(str(exc))
            return
        self.signals.done.emit(
            {
                "pending": int(tasks.get("pending") or 0),
                "running": int(tasks.get("running") or 0),
                "review": int(review.get("total") or 0),
            }
        )


class MainWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("MAI — Biblioteca Local")
        self.resize(1400, 900)
        self.setAcceptDrops(True)
        self.library_service = LibraryService()
        self.collection_service = CollectionService()
        self.backend = BackendClient()
        self.current_detail: EditionDetail | None = None
        self._current_cover_url: str | None = None
        self._sidebar_user_override: bool | None = None
        self._sidebar_compact = False
        self._inspector_user_hidden = False
        self._inspector_width = INSPECTOR_WIDTH
        self._page_wants_inspector = True
        self._backend_ok = False
        self._backend_url = self.backend.base_url
        self._backend_started_by_us = False
        self._probe_running = False
        self._probe_pool = QThreadPool(self)
        self._probe_pool.setMaxThreadCount(1)
        self._probe_timer = QTimer(self)
        self._probe_timer.setInterval(10000)
        self._probe_timer.timeout.connect(self._run_probe)  # type: ignore[attr-defined]
        self._build_ui()
        self._install_global_drop_filter()

    def _build_ui(self) -> None:
        self.stack = QStackedWidget()
        self.stack.setAcceptDrops(True)

        # ---------------- sidebar
        self.nav_list = QListWidget()
        self.nav_list.setObjectName("navList")
        self.nav_list.setFrameShape(QFrame.Shape.NoFrame)
        self.nav_list.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.nav_list.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.nav_list.setSelectionMode(QAbstractItemView.SelectionMode.SingleSelection)
        self.nav_list.setSpacing(1)
        self.nav_list.setIconSize(QSize(20, 20))
        self.nav_list.setMouseTracking(True)
        self.nav_delegate = _NavDelegate(self.nav_list)
        self.nav_list.setItemDelegate(self.nav_delegate)

        self.collection_tree = CollectionTree(self.collection_service)
        self.collection_tree.setAcceptDrops(True)
        self.collection_tree.setIndentation(14)
        self.collection_tree.filter_changed.connect(self._on_collection_filter_changed)  # type: ignore[attr-defined]

        self.reading_list = QListWidget()
        self.reading_list.setObjectName("readingList")
        self.reading_list.setFrameShape(QFrame.Shape.NoFrame)
        self.reading_list.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.reading_list.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        for label, value in (("Não lidos", "unread"), ("Lidos", "read")):
            item = QListWidgetItem(label)
            item.setData(Qt.ItemDataRole.UserRole, value)
            self.reading_list.addItem(item)
        for i in range(self.reading_list.count()):
            self.reading_list.item(i).setSizeHint(QSize(0, 30))
        self.reading_list.setFixedHeight(2 * 30 + 6)
        self.reading_list.itemClicked.connect(self._on_reading_clicked)  # type: ignore[attr-defined]

        self.sidebar = QWidget()
        self.sidebar.setObjectName("sidebar")
        self.sidebar.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        sidebar_layout = QVBoxLayout(self.sidebar)
        sidebar_layout.setContentsMargins(10, 14, 10, 12)
        sidebar_layout.setSpacing(6)

        brand = QHBoxLayout()
        brand.setSpacing(8)
        self.brand_mark = QLabel("M")
        self.brand_mark.setObjectName("brandMark")
        self.brand_mark.setFont(serif_font(22, bold=True))
        self.brand_mark.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.brand_mark.setFixedWidth(34)
        brand_text = QVBoxLayout()
        brand_text.setSpacing(0)
        self.brand_name = QLabel("MAI")
        self.brand_name.setObjectName("brandName")
        self.brand_name.setFont(serif_font(14, bold=True))
        self.brand_tagline = QLabel("Biblioteca local")
        self.brand_tagline.setObjectName("sectionLabel")
        brand_text.addWidget(self.brand_name)
        brand_text.addWidget(self.brand_tagline)
        brand.addWidget(self.brand_mark)
        brand.addLayout(brand_text, 1)
        sidebar_layout.addLayout(brand)
        sidebar_layout.addSpacing(8)

        self.collections_label = QLabel("COLEÇÕES")
        self.collections_label.setObjectName("sectionLabel")
        sidebar_layout.addWidget(self.collections_label)
        sidebar_layout.addWidget(self.collection_tree, 1)

        self.reading_label = QLabel("ESTADO DE LEITURA")
        self.reading_label.setObjectName("sectionLabel")
        sidebar_layout.addWidget(self.reading_label)
        sidebar_layout.addWidget(self.reading_list)

        self.tools_label = QLabel("FERRAMENTAS")
        self.tools_label.setObjectName("sectionLabel")
        sidebar_layout.addWidget(self.tools_label)
        sidebar_layout.addWidget(self.nav_list)
        self.sidebar.setFixedWidth(SIDEBAR_WIDTH)

        self.inspector_stack = QStackedWidget()
        self.inspector_stack.setObjectName("inspector")
        self.inspector_stack.setMinimumWidth(300)

        # ---------------- topbar
        self._build_topbar()

        central = QWidget()
        outer = QVBoxLayout(central)
        outer.setContentsMargins(0, 0, 0, 0)
        outer.setSpacing(0)
        self._central_layout = outer

        body = QWidget()
        body_layout = QHBoxLayout(body)
        body_layout.setContentsMargins(0, 0, 0, 0)
        body_layout.setSpacing(0)

        self.splitter = QSplitter(Qt.Orientation.Horizontal)
        self.splitter.setChildrenCollapsible(False)
        self.splitter.addWidget(self.stack)
        self.splitter.addWidget(self.inspector_stack)
        self.splitter.setStretchFactor(0, 1)
        self.splitter.setStretchFactor(1, 0)
        self.splitter.setSizes([900, INSPECTOR_WIDTH])
        self.splitter.splitterMoved.connect(self._remember_inspector_width)  # type: ignore[attr-defined]

        right = QWidget()
        right_layout = QVBoxLayout(right)
        right_layout.setContentsMargins(0, 0, 0, 0)
        right_layout.setSpacing(0)
        right_layout.addWidget(self.topbar)
        self._right_layout = right_layout
        self._right_layout.addWidget(self.splitter, 1)

        body_layout.addWidget(self.sidebar)
        body_layout.addWidget(right, 1)
        outer.addWidget(body, 1)
        central.setMinimumSize(880, 560)  # evita que o conteúdo das páginas force a janela a crescer
        self.setCentralWidget(central)
        self._drop_overlay = _DropOverlay(self)
        self._drop_overlay.setGeometry(self.rect())

        self.library_page = LibraryPage(self.library_service)
        self.library_page.setAcceptDrops(True)
        self.library_page.table.setAcceptDrops(True)
        self.library_page.table.viewport().setAcceptDrops(True)
        self.library_page.grid.setAcceptDrops(True)
        self.library_page.grid.viewport().setAcceptDrops(True)
        self.library_page.request_upload.connect(self._open_import_dialog)  # type: ignore[attr-defined]
        self.library_page.request_scan.connect(self._run_import_scan)  # type: ignore[attr-defined]
        self.library_page.request_watcher.connect(self._start_import_watcher)  # type: ignore[attr-defined]
        self.library_page.request_clear_filters.connect(self._clear_filters)  # type: ignore[attr-defined]
        self.library_page.open_requested.connect(self._on_open_requested)  # type: ignore[attr-defined]
        self.library_page.loaded.connect(self._on_library_loaded)  # type: ignore[attr-defined]
        self.stack.addWidget(self.library_page)
        self.filter_button.setMenu(self.library_page.filter_menu)
        self.view_button.setMenu(self.library_page.view_menu)
        self.search_edit.textChanged.connect(self._on_search_changed)  # type: ignore[attr-defined]
        self.search_edit.returnPressed.connect(self._show_library_page)  # type: ignore[attr-defined]

        self.review_page = ReviewPage(self.backend)
        self.organizer_page = OrganizerPanel(self.backend)
        self.import_page = ImportPanel(self.backend)
        for page in [
            self.review_page,
            self.organizer_page,
            self.import_page,
        ]:
            page.setAcceptDrops(True)
        self.import_page.ingested.connect(self._on_ingest_completed)  # type: ignore[attr-defined]
        self.import_page.upload_error.connect(self._on_upload_error)  # type: ignore[attr-defined]
        self.import_page.upload_finished.connect(self._on_upload_finished)  # type: ignore[attr-defined]
        self.tasks_page = TasksPage(self.backend)
        self.metrics_page = MetricsPage(self.library_service)
        self.settings_page = SettingsPage()
        for page in [self.tasks_page, self.metrics_page, self.settings_page]:
            page.setAcceptDrops(True)

        for page in [
            self.review_page,
            self.organizer_page,
            self.import_page,
            self.tasks_page,
            self.metrics_page,
            self.settings_page,
        ]:
            self.stack.addWidget(page)

        self._build_inspector()
        self._build_navigation()
        self._build_toolbar()
        self._build_shortcuts()
        self._set_current_page(self.library_page)
        self._apply_responsive_layout(self.width())

    def _build_topbar(self) -> None:
        self.topbar = QFrame()
        self.topbar.setObjectName("topbar")
        self.topbar.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        row = QHBoxLayout(self.topbar)
        row.setContentsMargins(16, 10, 16, 10)
        row.setSpacing(8)

        self.sidebar_toggle = QToolButton()
        self.sidebar_toggle.setIcon(make_icon("sidebar", COLORS.text, COLORS.primary))
        self.sidebar_toggle.setIconSize(QSize(20, 20))
        self.sidebar_toggle.setToolTip("Expandir/recolher a barra lateral (Ctrl+B)")
        self.sidebar_toggle.clicked.connect(self.toggle_sidebar)  # type: ignore[attr-defined]
        row.addWidget(self.sidebar_toggle)

        self.search_edit = QLineEdit()
        self.search_edit.setObjectName("globalSearch")
        self.search_edit.setPlaceholderText("Buscar por título, autor, tag ou ISBN…  (Ctrl+F)")
        self.search_edit.setClearButtonEnabled(True)
        self.search_edit.setMinimumWidth(180)
        self.search_edit.setMaximumWidth(560)
        self.search_edit.addAction(make_icon("search", COLORS.text_muted), QLineEdit.ActionPosition.LeadingPosition)
        self.sidebar_search = self.search_edit  # alias retrocompatível
        row.addWidget(self.search_edit, 3)
        row.addStretch(1)

        self.task_indicator = QLabel("")
        self.task_indicator.setObjectName("taskIndicator")
        self.task_indicator.setVisible(False)
        row.addWidget(self.task_indicator)

        self.filter_button = QToolButton()
        self.filter_button.setText("Filtros")
        self.filter_button.setIcon(make_icon("filter", COLORS.text, COLORS.primary))
        self.filter_button.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.filter_button.setPopupMode(QToolButton.ToolButtonPopupMode.InstantPopup)
        self.filter_button.setToolTip("Filtros da biblioteca")
        self.view_button = QToolButton()
        self.view_button.setText("Visualização")
        self.view_button.setIcon(make_icon("grid", COLORS.text, COLORS.primary))
        self.view_button.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.view_button.setPopupMode(QToolButton.ToolButtonPopupMode.InstantPopup)
        self.view_button.setToolTip("Grade/tabela, tamanho das capas e colunas")
        self.inspector_toggle = QToolButton()
        self.inspector_toggle.setIcon(make_icon("panel", COLORS.text, COLORS.primary))
        self.inspector_toggle.setCheckable(True)
        self.inspector_toggle.setChecked(True)
        self.inspector_toggle.setToolTip("Mostrar/ocultar o painel de detalhes (Ctrl+I)")
        self.inspector_toggle.clicked.connect(self.toggle_inspector)  # type: ignore[attr-defined]
        for b in (self.filter_button, self.view_button, self.inspector_toggle):
            b.setIconSize(QSize(18, 18))
            row.addWidget(b)

        self.import_button = QPushButton("Importar livros")
        self.import_button.setObjectName("primaryButton")
        self.import_button.setIcon(make_icon("import", "#FFFFFF"))
        self.import_button.setToolTip("Importar arquivos (EPUB, PDF, MOBI)")
        self.import_button.clicked.connect(self._open_import_dialog)  # type: ignore[attr-defined]
        row.addWidget(self.import_button)

    def _build_navigation(self) -> None:
        self.nav_items: list[tuple[str, QWidget]] = []

        def add_item(title: str, page: QWidget, icon_name: str) -> None:
            item = QListWidgetItem(make_icon(icon_name, COLORS.sidebar_muted, "#FFFFFF"), title)
            item.setData(Qt.ItemDataRole.UserRole, page)
            item.setData(_ROLE_NAV_ICON, icon_name)
            item.setToolTip(title)
            self.nav_list.addItem(item)
            self.nav_items.append((title, page))

        add_item("Biblioteca", self.library_page, "library")
        add_item("Importar", self.import_page, "import")
        add_item("Organizador", self.organizer_page, "organizer")
        add_item("Revisão", self.review_page, "review")
        add_item("Tarefas", self.tasks_page, "tasks")
        add_item("Métricas", self.metrics_page, "metrics")
        add_item("Configurações", self.settings_page, "settings")

        # Mostra todas as ferramentas sem rolagem; a árvore de coleções ocupa o resto.
        row_h = self.nav_list.sizeHintForRow(0) if self.nav_list.count() else 38
        self.nav_list.setFixedHeight(self.nav_list.count() * (row_h + self.nav_list.spacing()) + 8)
        self.nav_list.currentRowChanged.connect(self._on_nav_changed)  # type: ignore[attr-defined]
        if self.nav_list.count() > 0:
            self.nav_list.blockSignals(True)
            self.nav_list.setCurrentRow(0)
            self.nav_list.blockSignals(False)

    # ---------------------------------------------------------- API/indicadores
    def set_backend_status(self, ok: bool, url: str, started_by_us: bool = False) -> None:
        self._backend_ok = ok
        self._backend_url = url
        self._backend_started_by_us = started_by_us
        if not hasattr(self, "_backend_label"):
            self._backend_label = QLabel()
            self.statusBar().addPermanentWidget(self._backend_label)
        if ok:
            origem = "iniciada pelo app" if started_by_us else "externa"
            self._backend_label.setText(f"● API online ({origem}) — {url}")
            self._backend_label.setStyleSheet(f"color: {COLORS.primary}; padding: 0 8px;")
            self._backend_label.setToolTip("")
            self._start_probe()
        else:
            self._backend_label.setText("● API offline — Importar/Revisão/Organizador/Tarefas indisponíveis")
            self._backend_label.setStyleSheet(f"color: {COLORS.danger}; padding: 0 8px;")
            self._backend_label.setToolTip(f"Sem resposta em {url}. Rode `mai-api` ou `make up`.")
            self._probe_timer.stop()
            self._apply_indicators(0, 0, 0)

    def _start_probe(self) -> None:
        if not self._probe_timer.isActive():
            self._probe_timer.start()
        self._run_probe()

    def _run_probe(self) -> None:
        if not getattr(self, "_backend_ok", False) or self._probe_running:
            return
        self._probe_running = True
        task = _BackendProbe(self._backend_url)
        task.signals.done.connect(self._on_probe_done)  # type: ignore[attr-defined]
        task.signals.failed.connect(self._on_probe_failed)  # type: ignore[attr-defined]
        self._probe_pool.start(task)

    def _on_probe_done(self, payload: dict) -> None:
        self._probe_running = False
        self._apply_indicators(payload.get("pending", 0), payload.get("running", 0), payload.get("review", 0))

    def _on_probe_failed(self, _message: str) -> None:
        self._probe_running = False
        if getattr(self, "_backend_ok", False):
            self.set_backend_status(False, self._backend_url)

    def _apply_indicators(self, pending: int, running: int, review: int) -> None:
        """Mostra apenas pendências reais; sem pendência, nada aparece."""
        active = pending + running
        self.task_indicator.setVisible(active > 0)
        if active > 0:
            self.task_indicator.setText(f"● {active} tarefa(s) em andamento")
            self.task_indicator.setToolTip(f"{running} executando · {pending} na fila")
        self._set_nav_badge(self.tasks_page, active)
        self._set_nav_badge(self.review_page, review)

    def _set_nav_badge(self, page: QWidget, count: int) -> None:
        for i, (_title, nav_page) in enumerate(self.nav_items):
            if nav_page is page:
                self.nav_list.item(i).setData(_ROLE_NAV_BADGE, int(count) if count else None)
        self.nav_list.viewport().update()

    def _on_nav_changed(self, index: int) -> None:
        if index < 0:
            return
        item = self.nav_list.item(index)
        if not item:
            return
        page = item.data(Qt.ItemDataRole.UserRole)
        if page:
            self._set_current_page(page)

    # -------------------------------------------------------- shell responsivo
    def toggle_sidebar(self) -> None:
        self._sidebar_user_override = not self._sidebar_compact
        self._set_sidebar_compact(self._sidebar_user_override)

    def _set_sidebar_compact(self, compact: bool) -> None:
        self._sidebar_compact = compact
        self.sidebar.setFixedWidth(SIDEBAR_COMPACT_WIDTH if compact else SIDEBAR_WIDTH)
        self.nav_delegate.compact = compact
        for w in (
            self.collection_tree,
            self.collections_label,
            self.reading_list,
            self.reading_label,
            self.tools_label,
            self.brand_name,
            self.brand_tagline,
        ):
            w.setVisible(not compact)
        self.brand_mark.setFixedWidth(SIDEBAR_COMPACT_WIDTH - 20 if compact else 34)
        self.nav_list.setUniformItemSizes(True)
        self.nav_list.doItemsLayout()
        self.nav_list.viewport().update()

    def _apply_responsive_layout(self, width: int) -> None:
        override = self._sidebar_user_override
        compact = override if override is not None else width < COMPACT_BREAKPOINT
        if compact != self._sidebar_compact or not hasattr(self, "_sidebar_applied"):
            self._sidebar_applied = True
            self._set_sidebar_compact(bool(compact))
        icon_only = width < COMPACT_BREAKPOINT
        style = Qt.ToolButtonStyle.ToolButtonIconOnly if icon_only else Qt.ToolButtonStyle.ToolButtonTextBesideIcon
        self.filter_button.setToolButtonStyle(style)
        self.view_button.setToolButtonStyle(style)
        if hasattr(self, "toolbar"):
            self.toolbar.setToolButtonStyle(
                Qt.ToolButtonStyle.ToolButtonIconOnly if icon_only else Qt.ToolButtonStyle.ToolButtonTextBesideIcon
            )
        self.import_button.setText("" if width < 900 else "Importar livros")

    def is_sidebar_compact(self) -> bool:
        return bool(getattr(self, "_sidebar_compact", False))

    def toggle_inspector(self) -> None:
        self._inspector_user_hidden = not self._inspector_user_hidden
        self._update_inspector_visibility()

    def _remember_inspector_width(self, *_args) -> None:
        sizes = self.splitter.sizes()
        if len(sizes) == 2 and sizes[1] > 0:
            self._inspector_width = sizes[1]

    def _update_inspector_visibility(self) -> None:
        wanted = getattr(self, "_page_wants_inspector", True)
        visible = wanted and not self._inspector_user_hidden
        self.inspector_stack.setVisible(visible)
        self.inspector_toggle.setChecked(visible)
        self.inspector_toggle.setEnabled(wanted)
        if visible:
            total = max(sum(self.splitter.sizes()), self.splitter.width(), 1)
            width = min(self._inspector_width, max(300, total - 320))
            self.splitter.setSizes([max(total - width, 100), width])

    def resizeEvent(self, event) -> None:  # pragma: no cover - GUI
        super().resizeEvent(event)
        if hasattr(self, "_drop_overlay"):
            self._drop_overlay.setGeometry(self.rect())
        if hasattr(self, "import_button"):
            self._apply_responsive_layout(self.width())

    def closeEvent(self, event) -> None:  # pragma: no cover - GUI
        self._probe_timer.stop()
        self._probe_pool.waitForDone(500)
        if hasattr(self, "library_page"):
            self.library_page.shutdown()
        super().closeEvent(event)

    # ------------------------------------------------------------- filtros
    def _on_reading_clicked(self, item: QListWidgetItem) -> None:
        # clicar de novo no item ativo desfaz o filtro
        value = item.data(Qt.ItemDataRole.UserRole)
        if self.library_page.read_status == value:
            self.reading_list.blockSignals(True)
            self.reading_list.clearSelection()
            self.reading_list.setCurrentItem(None)
            self.reading_list.blockSignals(False)
            value = None
        self.library_page.set_read_status_filter(value)
        self._update_library_title()
        if self.stack.currentWidget() != self.library_page:
            self._set_current_page(self.library_page)

    def _clear_filters(self) -> None:
        self.search_edit.blockSignals(True)
        self.search_edit.clear()
        self.search_edit.blockSignals(False)
        self.reading_list.blockSignals(True)
        self.reading_list.clearSelection()
        self.reading_list.setCurrentItem(None)
        self.reading_list.blockSignals(False)
        lp = self.library_page
        lp.query_text = ""
        lp.read_status = None
        lp.format_filter = None
        lp._format_actions[None].setChecked(True)  # type: ignore[attr-defined]
        lp.collection_id = None
        lp.unfiled_only = False
        self.collection_tree.refresh()  # volta a "Todos os itens" e recarrega a lista
        lp.refresh()
        self._update_library_title()

    def _update_library_title(self) -> None:
        collection_id, unfiled = self.collection_tree.current_filter()
        title = "Biblioteca"
        if unfiled:
            title = "Sem coleção"
        elif collection_id is not None:
            item = self.collection_tree.currentItem()
            title = item.text(0).split(" (", 1)[0] if item else "Coleção"
        status = self.library_page.read_status
        if status:
            title += " · " + ("Lidos" if status == "read" else "Não lidos")
        if self.library_page.query_text:
            title = "Resultados da busca"
        self.library_page.set_title(title)

    def _on_open_requested(self, edition_id: int) -> None:
        self.library_page.select_edition(edition_id)
        self._update_detail()
        self._open_reader_current()

    def _on_library_loaded(self, _count: int) -> None:
        if not self.library_page.selected_rows():
            self._populate_detail(None)
        self._update_collection_actions()

    def set_search_text(self, text: str) -> None:
        self.search_edit.setText(text)

    def focus_search(self) -> None:
        self.search_edit.setFocus()
        self.search_edit.selectAll()

    def _build_inspector(self) -> None:
        self.detail_panel = DetailPanel()
        self.detail_panel.setAcceptDrops(True)
        self.detail_panel.bind_save(self._save_detail)
        self.detail_panel.bind_fetch(self._fetch_detail)

        self.context_panel = _InspectorContext()
        self.empty_inspector = QWidget()

        self.inspector_stack.addWidget(self.detail_panel)
        self.inspector_stack.addWidget(self.context_panel)
        self.inspector_stack.addWidget(self.empty_inspector)

        self.inspector_stack.setCurrentWidget(self.detail_panel)

        table = self.library_page.table
        table.selectionModel().selectionChanged.connect(self._update_detail)  # type: ignore[attr-defined]
        table.selectionModel().selectionChanged.connect(self._update_collection_actions)  # type: ignore[attr-defined]

    def _build_toolbar(self) -> None:
        self.toolbar = QToolBar("MAI", self)
        self.toolbar.setObjectName("contextToolbar")
        self.toolbar.setMovable(False)
        self.toolbar.setIconSize(QSize(18, 18))
        self.toolbar.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        # Barra de ações contextual logo abaixo da topbar (dentro da área central).
        self._right_layout.insertWidget(1, self.toolbar)
        style = self.style()

        self.action_new_collection = QAction("Nova coleção", self)
        self.action_new_collection.triggered.connect(lambda: self.collection_tree.prompt_new_collection())  # type: ignore[attr-defined]
        if style:
            self.action_new_collection.setIcon(style.standardIcon(style.StandardPixmap.SP_FileDialogNewFolder))
        self.toolbar.addAction(self.action_new_collection)

        self.action_add_to_collection = QAction("Adicionar selecionados", self)
        self.action_add_to_collection.triggered.connect(self._add_selected_to_collection)  # type: ignore[attr-defined]
        if style:
            self.action_add_to_collection.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogYesButton))
        self.toolbar.addAction(self.action_add_to_collection)

        self.action_remove_from_collection = QAction("Remover selecionados", self)
        self.action_remove_from_collection.triggered.connect(self._remove_selected_from_collection)  # type: ignore[attr-defined]
        if style:
            self.action_remove_from_collection.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogCancelButton))
        self.toolbar.addAction(self.action_remove_from_collection)

        self.action_bulk_edit = QAction("Editar em lote", self)
        self.action_bulk_edit.triggered.connect(self._open_bulk_edit_dialog)  # type: ignore[attr-defined]
        if style:
            self.action_bulk_edit.setIcon(style.standardIcon(style.StandardPixmap.SP_FileDialogDetailedView))
        self.toolbar.addAction(self.action_bulk_edit)

        self.action_read = QAction("Ler", self)
        self.action_read.triggered.connect(self._open_reader_current)  # type: ignore[attr-defined]
        if style and hasattr(style.StandardPixmap, "SP_MediaPlay"):
            self.action_read.setIcon(style.standardIcon(style.StandardPixmap.SP_MediaPlay))
        elif style:
            self.action_read.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogOpenButton))
        self.toolbar.addAction(self.action_read)

        self.action_delete_selected = QAction("Excluir selecionados", self)
        self.action_delete_selected.triggered.connect(self._delete_selected)  # type: ignore[attr-defined]
        if style:
            self.action_delete_selected.setIcon(style.standardIcon(style.StandardPixmap.SP_TrashIcon))
        self.toolbar.addAction(self.action_delete_selected)

        sep_library = self.toolbar.addSeparator()

        self.action_refresh = QAction("Recarregar", self)
        self.action_refresh.triggered.connect(self._refresh_all)  # type: ignore[attr-defined]
        if style:
            self.action_refresh.setIcon(style.standardIcon(style.StandardPixmap.SP_BrowserReload))
        self.toolbar.addAction(self.action_refresh)

        sep_import = self.toolbar.addSeparator()

        self.action_import_upload = QAction("Importar arquivo", self)
        self.action_import_upload.triggered.connect(self._open_import_dialog)  # type: ignore[attr-defined]
        if style:
            self.action_import_upload.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogOpenButton))
        self.toolbar.addAction(self.action_import_upload)

        self.action_import_scan = QAction("Executar scan", self)
        self.action_import_scan.triggered.connect(self._run_import_scan)  # type: ignore[attr-defined]
        if style:
            self.action_import_scan.setIcon(style.standardIcon(style.StandardPixmap.SP_FileDialogContentsView))
        self.toolbar.addAction(self.action_import_scan)

        self.action_import_watch = QAction("Iniciar watcher", self)
        self.action_import_watch.triggered.connect(self._start_import_watcher)  # type: ignore[attr-defined]
        if style:
            self.action_import_watch.setIcon(style.standardIcon(style.StandardPixmap.SP_MediaPlay))
        self.toolbar.addAction(self.action_import_watch)

        self.action_import_stop = QAction("Parar watcher", self)
        self.action_import_stop.triggered.connect(self._stop_import_watcher)  # type: ignore[attr-defined]
        if style:
            self.action_import_stop.setIcon(style.standardIcon(style.StandardPixmap.SP_MediaStop))
        self.toolbar.addAction(self.action_import_stop)

        sep_organizer = self.toolbar.addSeparator()

        self.action_organizer_refresh = QAction("Atualizar manifesto", self)
        self.action_organizer_refresh.triggered.connect(self.organizer_page.refresh)  # type: ignore[attr-defined]
        if style:
            self.action_organizer_refresh.setIcon(style.standardIcon(style.StandardPixmap.SP_BrowserReload))
        self.toolbar.addAction(self.action_organizer_refresh)

        self.action_organizer_apply = QAction("Aplicar manifesto", self)
        self.action_organizer_apply.triggered.connect(self.organizer_page.apply_manifest)  # type: ignore[attr-defined]
        if style:
            self.action_organizer_apply.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogApplyButton))
        self.toolbar.addAction(self.action_organizer_apply)

        self.action_organizer_rollback = QAction("Rollback", self)
        self.action_organizer_rollback.triggered.connect(self.organizer_page.rollback_manifest)  # type: ignore[attr-defined]
        if style:
            self.action_organizer_rollback.setIcon(style.standardIcon(style.StandardPixmap.SP_ArrowBack))
        self.toolbar.addAction(self.action_organizer_rollback)

        sep_review = self.toolbar.addSeparator()

        self.action_review_refresh = QAction("Atualizar revisão", self)
        self.action_review_refresh.triggered.connect(self.review_page.refresh)  # type: ignore[attr-defined]
        if style:
            self.action_review_refresh.setIcon(style.standardIcon(style.StandardPixmap.SP_BrowserReload))
        self.toolbar.addAction(self.action_review_refresh)

        self.action_review_accept = QAction("Aceitar", self)
        self.action_review_accept.triggered.connect(self.review_page.accept_selection)  # type: ignore[attr-defined]
        if style:
            self.action_review_accept.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogYesButton))
        self.toolbar.addAction(self.action_review_accept)

        self.action_review_reject = QAction("Rejeitar", self)
        self.action_review_reject.triggered.connect(self.review_page.reject_selection)  # type: ignore[attr-defined]
        if style:
            self.action_review_reject.setIcon(style.standardIcon(style.StandardPixmap.SP_DialogCancelButton))
        self.toolbar.addAction(self.action_review_reject)

        sep_tasks = self.toolbar.addSeparator()

        self.action_tasks_refresh = QAction("Atualizar tarefas", self)
        self.action_tasks_refresh.triggered.connect(self.tasks_page.refresh)  # type: ignore[attr-defined]
        if style:
            self.action_tasks_refresh.setIcon(style.standardIcon(style.StandardPixmap.SP_BrowserReload))
        self.toolbar.addAction(self.action_tasks_refresh)

        self.action_metrics_refresh = QAction("Atualizar métricas", self)
        self.action_metrics_refresh.triggered.connect(self.metrics_page.refresh)  # type: ignore[attr-defined]
        if style:
            self.action_metrics_refresh.setIcon(style.standardIcon(style.StandardPixmap.SP_BrowserReload))
        self.toolbar.addAction(self.action_metrics_refresh)

        self._toolbar_groups = {
            self.library_page: [
                self.action_new_collection,
                self.action_add_to_collection,
                self.action_remove_from_collection,
                self.action_bulk_edit,
                self.action_read,
                self.action_delete_selected,
                sep_library,
                self.action_refresh,
            ],
            self.import_page: [
                self.action_import_upload,
                self.action_import_scan,
                self.action_import_watch,
                self.action_import_stop,
                sep_import,
                self.action_refresh,
            ],
            self.organizer_page: [
                self.action_organizer_refresh,
                self.action_organizer_apply,
                self.action_organizer_rollback,
                sep_organizer,
                self.action_refresh,
            ],
            self.review_page: [
                self.action_review_refresh,
                self.action_review_accept,
                self.action_review_reject,
                sep_review,
                self.action_refresh,
            ],
            self.tasks_page: [
                self.action_tasks_refresh,
                sep_tasks,
                self.action_refresh,
            ],
            self.metrics_page: [
                self.action_metrics_refresh,
                self.action_refresh,
            ],
            self.settings_page: [
                self.action_refresh,
            ],
        }

        self._toolbar_all_actions = [
            self.action_new_collection,
            self.action_add_to_collection,
            self.action_remove_from_collection,
            self.action_bulk_edit,
            self.action_read,
            self.action_delete_selected,
            sep_library,
            self.action_refresh,
            self.action_import_upload,
            self.action_import_scan,
            self.action_import_watch,
            self.action_import_stop,
            sep_import,
            self.action_organizer_refresh,
            self.action_organizer_apply,
            self.action_organizer_rollback,
            sep_organizer,
            self.action_review_refresh,
            self.action_review_accept,
            self.action_review_reject,
            sep_review,
            self.action_tasks_refresh,
            sep_tasks,
            self.action_metrics_refresh,
        ]

        self._update_toolbar_context()
        self._update_collection_actions()

    def _build_shortcuts(self) -> None:
        self.shortcut_delete_table = QShortcut(QKeySequence.Delete, self.library_page.table)
        self.shortcut_delete_table.setContext(Qt.ShortcutContext.WidgetWithChildrenShortcut)
        self.shortcut_delete_table.activated.connect(self._delete_selected)  # type: ignore[attr-defined]
        self.shortcut_delete_grid = QShortcut(QKeySequence.Delete, self.library_page.grid)
        self.shortcut_delete_grid.setContext(Qt.ShortcutContext.WidgetWithChildrenShortcut)
        self.shortcut_delete_grid.activated.connect(self._delete_selected)  # type: ignore[attr-defined]

        self.shortcut_edit_table = QShortcut(QKeySequence("F2"), self.library_page.table)
        self.shortcut_edit_table.setContext(Qt.ShortcutContext.WidgetWithChildrenShortcut)
        self.shortcut_edit_table.activated.connect(self._focus_title_shortcut)  # type: ignore[attr-defined]
        self.shortcut_edit_grid = QShortcut(QKeySequence("F2"), self.library_page.grid)
        self.shortcut_edit_grid.setContext(Qt.ShortcutContext.WidgetWithChildrenShortcut)
        self.shortcut_edit_grid.activated.connect(self._focus_title_shortcut)  # type: ignore[attr-defined]

        self.shortcut_bulk_edit_table = QShortcut(QKeySequence("Ctrl+E"), self.library_page.table)
        self.shortcut_bulk_edit_table.setContext(Qt.ShortcutContext.WidgetWithChildrenShortcut)
        self.shortcut_bulk_edit_table.activated.connect(self._open_bulk_edit_dialog)  # type: ignore[attr-defined]
        self.shortcut_bulk_edit_grid = QShortcut(QKeySequence("Ctrl+E"), self.library_page.grid)
        self.shortcut_bulk_edit_grid.setContext(Qt.ShortcutContext.WidgetWithChildrenShortcut)
        self.shortcut_bulk_edit_grid.activated.connect(self._open_bulk_edit_dialog)  # type: ignore[attr-defined]

        for seq, handler in (
            ("Ctrl+F", self.focus_search),
            ("Ctrl+B", self.toggle_sidebar),
            ("Ctrl+I", self.toggle_inspector),
            ("Ctrl+1", lambda: self.library_page._set_view_mode("grid")),
            ("Ctrl+2", lambda: self.library_page._set_view_mode("list")),
        ):
            shortcut = QShortcut(QKeySequence(seq), self)
            shortcut.setContext(Qt.ShortcutContext.WindowShortcut)
            shortcut.activated.connect(handler)  # type: ignore[attr-defined]
            setattr(self, "_shortcut_" + seq.replace("+", "_").lower(), shortcut)

    def _install_global_drop_filter(self) -> None:  # pragma: no cover - GUI
        app = QApplication.instance()
        if not app:
            return
        self._drop_filter = _GlobalFileDropFilter(self)
        app.installEventFilter(self._drop_filter)

    def _on_search_changed(self, text: str) -> None:
        self.library_page.set_query(text)
        self._update_library_title()
        if self.stack.currentWidget() != self.library_page:
            self._set_current_page(self.library_page)

    def _show_library_page(self) -> None:
        self._set_current_page(self.library_page)

    def _set_current_page(self, page: QWidget) -> None:
        if self.stack.currentWidget() != page:
            self.stack.setCurrentWidget(page)
        self._sync_nav_for_page(page)
        self._apply_inspector_context(page)
        self._update_toolbar_context()
        self._update_collection_actions()

    def _sync_nav_for_page(self, page: QWidget) -> None:
        target_index = None
        for idx, (_, nav_page) in enumerate(self.nav_items):
            if nav_page == page:
                target_index = idx
                break
        if target_index is None:
            return
        if self.nav_list.currentRow() == target_index:
            return
        self.nav_list.blockSignals(True)
        self.nav_list.setCurrentRow(target_index)
        self.nav_list.blockSignals(False)

    def _apply_inspector_context(self, page: QWidget) -> None:
        if page == self.library_page:
            self._page_wants_inspector = True
            self.inspector_stack.setCurrentWidget(self.detail_panel)
            self._update_inspector_visibility()
            return
        if page == self.settings_page:
            self._page_wants_inspector = False
            self._update_inspector_visibility()
            return

        context_map = {
            self.import_page: (
                "Importação",
                "Envie arquivos, execute scan ou ative o watcher para ingestão contínua.",
            ),
            self.organizer_page: (
                "Organizador",
                "Aplique manifestos e acompanhe as operações de organização.",
            ),
            self.review_page: (
                "Revisão",
                "Aceite ou rejeite candidatos com base no score.",
            ),
            self.tasks_page: (
                "Tarefas",
                "Acompanhe filas e o progresso das operações em background.",
            ),
            self.metrics_page: (
                "Métricas",
                "Resumo do acervo e distribuições por formato, tag e ano.",
            ),
        }
        title, body = context_map.get(page, ("Contexto", "Selecione um modulo."))
        self.context_panel.set_content(title, body)
        self._page_wants_inspector = True
        self.inspector_stack.setCurrentWidget(self.context_panel)
        self._update_inspector_visibility()

    def _update_toolbar_context(self) -> None:
        page = self.stack.currentWidget()
        allowed = set(self._toolbar_groups.get(page, []))
        for action in self._toolbar_all_actions:
            action.setVisible(action in allowed)

    def _open_import_dialog(self) -> None:
        self._set_current_page(self.import_page)
        self.import_page.select_file()
        self.import_page.upload_file()

    def _run_import_scan(self) -> None:
        self._set_current_page(self.import_page)
        self.import_page.run_scan()

    def _start_import_watcher(self) -> None:
        self._set_current_page(self.import_page)
        self.import_page.start_watcher()

    def _stop_import_watcher(self) -> None:
        self._set_current_page(self.import_page)
        self.import_page.stop_watcher()

    def _refresh_all(self) -> None:
        self.collection_tree.refresh()
        self.library_page.refresh()
        self._update_collection_actions()
        if hasattr(self, "metrics_page"):
            self.metrics_page.refresh()

    def _show_drop_overlay(self, count: int) -> None:  # pragma: no cover - GUI
        self._drop_overlay.set_count(count)
        self._drop_overlay.setGeometry(self.rect())
        self._drop_overlay.raise_()
        self._drop_overlay.show()

    def _hide_drop_overlay(self) -> None:  # pragma: no cover - GUI
        self._drop_overlay.hide()

    def _on_ingest_completed(self, edition_id: int) -> None:
        on_library = self.stack.currentWidget() == self.library_page
        self._refresh_all()
        if on_library:
            self.library_page.select_edition(edition_id)  # aplicada quando a carga em background terminar
        self.statusBar().showMessage(f"Ingestão concluída (edition_id={edition_id}).", 8000)

    def _drop_paths_from_event(self, event) -> list[str]:  # pragma: no cover - GUI
        mime = event.mimeData()
        raw_paths: list[str] = []

        def _add(path: str) -> None:
            value = (path or "").strip()
            if not value:
                return
            if Path(value).suffix.lower() not in _SUPPORTED_DROP_EXTENSIONS:
                return
            raw_paths.append(value)

        if mime.hasUrls():
            for url in mime.urls():
                if url.isLocalFile():
                    _add(url.toLocalFile())
                else:
                    _add(url.toString())

        for fmt in ("text/uri-list", "x-special/gnome-copied-files"):
            if not mime.hasFormat(fmt):
                continue
            data = bytes(mime.data(fmt)).decode("utf-8", errors="ignore")
            for idx, raw in enumerate(data.splitlines()):
                line = raw.strip()
                if not line or line.startswith("#"):
                    continue
                if fmt == "x-special/gnome-copied-files" and idx == 0 and line.lower() in {"copy", "cut"}:
                    continue
                if line.startswith("file://"):
                    _add(QUrl(line).toLocalFile())
                else:
                    _add(line)

        for fmt in (
            'application/x-qt-windows-mime;value="FileNameW"',
            'application/x-qt-windows-mime;value="FileName"',
        ):
            if not mime.hasFormat(fmt):
                continue
            raw = bytes(mime.data(fmt))
            if "FileNameW" in fmt:
                text = raw.decode("utf-16le", errors="ignore")
            else:
                text = raw.decode("utf-8", errors="ignore")
            for part in text.split("\x00"):
                _add(part)

        if mime.hasText():
            text = (mime.text() or "").strip()
            for raw in text.splitlines():
                line = raw.strip()
                if not line or line.startswith("#"):
                    continue
                if line.startswith("file://"):
                    _add(QUrl(line).toLocalFile())
                else:
                    _add(line)

        if os.getenv("MAI_QT_DND_DEBUG"):
            print(
                "DnD mime formats:",
                mime.formats(),
                "urls:",
                len(mime.urls()) if mime.hasUrls() else 0,
                "text_len:",
                len(mime.text() or "") if mime.hasText() else 0,
                "paths:",
                raw_paths[:3],
            )

        seen: set[str] = set()
        paths: list[str] = []
        for item in raw_paths:
            if item in seen:
                continue
            seen.add(item)
            paths.append(item)
        return paths

    def _accept_drag_event(self, event) -> bool:  # pragma: no cover - GUI
        paths = self._drop_paths_from_event(event)
        if paths:
            self._show_drop_overlay(len(paths))
            event.setDropAction(Qt.DropAction.CopyAction)
            event.acceptProposedAction()
            return True
        self._hide_drop_overlay()
        return False

    def _handle_drop_event(self, event) -> bool:  # pragma: no cover - GUI
        paths = self._drop_paths_from_event(event)
        if not paths:
            self._hide_drop_overlay()
            return False
        self._hide_drop_overlay()

        existing: list[str] = []
        missing: list[str] = []
        for p in paths:
            path = Path(p)
            if path.is_file():
                existing.append(str(path))
                continue
            if path.is_absolute() and Path("/host").exists():
                alt = Path("/host") / path.relative_to("/")
                if alt.is_file():
                    existing.append(str(alt))
                    continue
            missing.append(str(path))

        if not existing:
            first = missing[0] if missing else ""
            msg = (
                "Não consegui acessar o arquivo dentro do ambiente atual.\n\n"
                f"Exemplo: {first}\n\n"
                "Se estiver rodando o Qt via Docker:\n"
                "- Garanta que você rodou `make qt` (sem sudo), para montar seu $HOME no container.\n"
                "- Agora também montamos a raiz em modo leitura (/host). Se o arquivo está em /run/media/... ele deve existir em /host/run/media/...\n"
            )
            QMessageBox.information(self, "Upload (drag-and-drop)", msg)
            self.statusBar().showMessage("Arquivo não acessível dentro do container.", 12000)
            event.ignore()
            return True

        if missing:
            self.statusBar().showMessage(
                f"{len(missing)} arquivo(s) não acessíveis; enviando {len(existing)} arquivo(s)…",
                8000,
            )

        self.statusBar().showMessage(f"Enviando {len(existing)} arquivo(s) para ingestão…")
        self.import_page.upload_files(existing)
        event.setDropAction(Qt.DropAction.CopyAction)
        event.acceptProposedAction()
        return True

    def _on_upload_error(self, message: str) -> None:
        self.statusBar().showMessage("Falha no upload. Abra a aba Importar para ver detalhes.", 12000)

    def _on_upload_finished(self, ok: int, failed: int) -> None:
        if ok == 0 and failed == 0:
            return
        self.statusBar().showMessage(f"Upload finalizado: {ok} ok, {failed} falha(s).", 12000)

    def dragEnterEvent(self, event) -> None:  # pragma: no cover - GUI
        if self._accept_drag_event(event):
            return
        event.ignore()

    def dragMoveEvent(self, event) -> None:  # pragma: no cover - GUI
        if self._accept_drag_event(event):
            return
        event.ignore()

    def dragLeaveEvent(self, event) -> None:  # pragma: no cover - GUI
        self._hide_drop_overlay()
        event.accept()

    def dropEvent(self, event) -> None:  # pragma: no cover - GUI
        if self._handle_drop_event(event):
            return
        event.ignore()

    def _update_detail(self, *_args) -> None:
        rows = self.library_page.selected_rows()
        if not rows:
            self._populate_detail(None)
        elif len(rows) > 1:
            self.current_detail = None
            self._current_cover_url = None
            self.detail_panel.set_detail(None)
            self.detail_panel.show_message(
                f"{len(rows)} livros selecionados",
                "Use “Editar em lote” (Ctrl+E) para tags, status e nota, ou “Excluir selecionados” na barra de ações.",
            )
        else:
            self._populate_detail(self.library_page.model.book_at(rows[0]))
        self._update_collection_actions()

    def _populate_detail(self, book):
        if not book:
            self.current_detail = None
            self._current_cover_url = None
            self.detail_panel.set_detail(None)
            return
        detail = self.library_service.get_detail(book.edition_id)
        self.current_detail = detail
        self._current_cover_url = book.cover_url
        self.detail_panel.set_detail(detail, cover_url=book.cover_url)

    def _save_detail(self, detail: EditionDetail) -> None:
        try:
            self.library_service.save_detail(detail)
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao salvar", str(exc))
            self.detail_panel.update_status("Erro ao salvar metadados.")
            return
        self.detail_panel.update_status("Metadados salvos.")
        self.statusBar().showMessage("Metadados salvos com sucesso.", 4000)
        self.library_page.refresh()
        if hasattr(self, "metrics_page"):
            self.metrics_page.refresh()

    def _fetch_detail(self) -> None:
        if not self.current_detail:
            QMessageBox.information(self, "Enriquecimento", "Selecione um item antes de buscar metadados.")
            return
        edition_id = self.current_detail.edition_id
        try:
            result = self.backend.fetch_providers(edition_id)
        except Exception as exc:
            QMessageBox.critical(self, "Enriquecimento", f"Falha ao consultar provedores: {exc}")
            self.detail_panel.update_status("Erro ao consultar provedores.")
            return
        top = result.get("top_score") or 0.0
        auto = result.get("auto_applied")
        QMessageBox.information(
            self,
            "Enriquecimento",
            f"Consulta concluída. Top score: {top:.2f} — {'Aplicado' if auto else 'Disponível para revisão'}.",
        )
        self.library_page.refresh()
        if hasattr(self, "metrics_page"):
            self.metrics_page.refresh()
        detail = self.library_service.get_detail(edition_id)
        self.detail_panel.set_detail(detail, cover_url=self._current_cover_url)

    def _on_collection_filter_changed(self, collection_id: int | None, unfiled_only: bool) -> None:
        self.library_page.set_collection_filter(collection_id=collection_id, unfiled_only=unfiled_only)
        self._update_library_title()
        if self.stack.currentWidget() != self.library_page:
            self._set_current_page(self.library_page)
        self._update_collection_actions()

    def _update_collection_actions(self) -> None:
        if not hasattr(self, "action_add_to_collection"):
            return
        if self.stack.currentWidget() != self.library_page:
            self.action_add_to_collection.setEnabled(False)
            self.action_remove_from_collection.setEnabled(False)
            if hasattr(self, "action_bulk_edit"):
                self.action_bulk_edit.setEnabled(False)
            if hasattr(self, "action_read"):
                self.action_read.setEnabled(False)
            if hasattr(self, "action_delete_selected"):
                self.action_delete_selected.setEnabled(False)
            return
        collection_id, unfiled = self.collection_tree.current_filter()
        has_collection_target = collection_id is not None and not unfiled
        has_selection = bool(self.library_page.selected_edition_ids())
        self.action_add_to_collection.setEnabled(has_collection_target and has_selection)
        self.action_remove_from_collection.setEnabled(has_collection_target and has_selection)
        if hasattr(self, "action_bulk_edit"):
            self.action_bulk_edit.setEnabled(has_selection)
        if hasattr(self, "action_read"):
            has_file = bool(self.current_detail and self.current_detail.files)
            self.action_read.setEnabled(has_selection and has_file)
        if hasattr(self, "action_delete_selected"):
            self.action_delete_selected.setEnabled(has_selection)

    def _add_selected_to_collection(self) -> None:
        collection_id, unfiled = self.collection_tree.current_filter()
        if collection_id is None or unfiled:
            QMessageBox.information(self, "Coleções", "Selecione uma coleção para adicionar itens.")
            return
        edition_ids = self.library_page.selected_edition_ids()
        if not edition_ids:
            QMessageBox.information(self, "Coleções", "Selecione um ou mais itens na biblioteca.")
            return
        try:
            self.collection_service.add_editions(collection_id, edition_ids)
        except Exception as exc:
            QMessageBox.critical(self, "Coleções", str(exc))
            return
        self.collection_tree.refresh(select_collection_id=collection_id)
        self.library_page.refresh()

    def _remove_selected_from_collection(self) -> None:
        collection_id, unfiled = self.collection_tree.current_filter()
        if collection_id is None or unfiled:
            QMessageBox.information(self, "Coleções", "Selecione uma coleção para remover itens.")
            return
        edition_ids = self.library_page.selected_edition_ids()
        if not edition_ids:
            QMessageBox.information(self, "Coleções", "Selecione um ou mais itens na biblioteca.")
            return
        try:
            self.collection_service.remove_editions(collection_id, edition_ids)
        except Exception as exc:
            QMessageBox.critical(self, "Coleções", str(exc))
            return
        self.collection_tree.refresh(select_collection_id=collection_id)
        self.library_page.refresh()

    def _delete_selected(self) -> None:
        edition_ids = self.library_page.selected_edition_ids()
        if not edition_ids:
            QMessageBox.information(self, "Excluir", "Selecione um ou mais itens na biblioteca.")
            return

        resp = QMessageBox.question(
            self,
            "Excluir do catálogo",
            f"Excluir {len(edition_ids)} item(ns) do catálogo?\n\n"
            "Isso remove a edição e os registros de arquivos associados (os arquivos no disco não serão apagados).",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if resp != QMessageBox.StandardButton.Yes:
            return

        try:
            result = self.library_service.delete_editions(edition_ids, delete_disk=False)
        except Exception as exc:
            QMessageBox.critical(self, "Excluir", str(exc))
            return

        deleted = int(result.get("deleted") or 0)
        deleted_files = int(result.get("deleted_files") or 0)
        errors = result.get("disk_errors") or []
        if errors:
            QMessageBox.warning(self, "Excluir", f"Concluído com avisos.\n\n{errors[0]}")
        else:
            QMessageBox.information(
                self,
                "Excluir",
                f"Exclusão concluída: {deleted} item(ns), {deleted_files} arquivo(s) removido(s) do catálogo.",
            )

        self.library_page.refresh()
        self.collection_tree.refresh()
        self._populate_detail(None)
        self._update_collection_actions()
        if hasattr(self, "metrics_page"):
            self.metrics_page.refresh()

    def _open_bulk_edit_dialog(self) -> None:
        edition_ids = self.library_page.selected_edition_ids()
        if not edition_ids:
            QMessageBox.information(self, "Editar em lote", "Selecione um ou mais itens na biblioteca.")
            return

        dialog = _BulkEditDialog(len(edition_ids), self)
        if dialog.exec() != QDialog.DialogCode.Accepted:
            return

        tags_raw = dialog.tags_edit.text()
        tags = [tag.strip() for tag in tags_raw.split(",") if tag.strip()]
        tags_param = tags if tags else None
        read_status = dialog.read_status_combo.currentData()
        rating_action, rating_value = dialog.rating_combo.currentData()
        rating_set = rating_action == "set"
        rating = rating_value if rating_set else None
        merge_tags = dialog.merge_tags.isChecked()

        if not tags_param and read_status is None and not rating_set:
            QMessageBox.information(self, "Editar em lote", "Nenhuma alteração definida.")
            return

        try:
            result = self.library_service.update_editions_bulk(
                edition_ids,
                tags=tags_param,
                merge_tags=merge_tags,
                read_status=read_status,
                rating=rating,
                rating_set=rating_set,
            )
        except Exception as exc:
            QMessageBox.critical(self, "Editar em lote", str(exc))
            return

        updated = int(result.get("updated") or 0)
        self.statusBar().showMessage(f"{updated} item(ns) atualizado(s).", 6000)
        self.library_page.refresh()
        self._update_collection_actions()
        if hasattr(self, "metrics_page"):
            self.metrics_page.refresh()
        if self.current_detail and self.current_detail.edition_id in edition_ids:
            detail = self.library_service.get_detail(self.current_detail.edition_id)
            self.current_detail = detail
            self.detail_panel.set_detail(detail, cover_url=self._current_cover_url)

    def _focus_title_shortcut(self) -> None:
        if not self.current_detail:
            self.statusBar().showMessage("Selecione um item para editar.", 4000)
            return
        if self._inspector_user_hidden:
            self._inspector_user_hidden = False
            self._update_inspector_visibility()
        self.detail_panel.focus_title()

    def _open_reader_current(self) -> None:
        if not self.current_detail or not self.current_detail.files:
            QMessageBox.information(self, "Leitor", "Nenhum arquivo associado para leitura.")
            return
        self.detail_panel.open_reader()
