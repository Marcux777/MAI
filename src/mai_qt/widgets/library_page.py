from __future__ import annotations

import time

from PySide6.QtCore import (
    QItemSelection,
    QItemSelectionModel,
    QModelIndex,
    QObject,
    QRect,
    QRectF,
    QRunnable,
    QSize,
    Qt,
    QThreadPool,
    QTimer,
    Signal,
    Slot,
)
from PySide6.QtGui import QColor, QFontMetrics, QPainter, QPen
from PySide6.QtWidgets import (
    QAbstractItemView,
    QApplication,
    QComboBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QListView,
    QMenu,
    QPushButton,
    QStackedWidget,
    QStyle,
    QStyledItemDelegate,
    QStyleOptionViewItem,
    QTableView,
    QToolButton,
    QVBoxLayout,
    QWidget,
)
from sqlalchemy.exc import OperationalError

from ..icons import make_icon
from ..library_model import BookRole, LibraryTableModel
from ..services import BookRow, LibraryService
from ..theme import COLORS, GRID_COVER_SIZES, RADII, TYPE, sans_font, serif_font
from .covers import elide_lines, paint_fallback_cover, shared_cover_store

DEFAULT_LIMIT = 5000
_NARROW_TABLE_WIDTH = 760  # abaixo disso a tabela oculta colunas secundárias

SORT_OPTIONS: list[tuple[str, int | None, Qt.SortOrder]] = [
    ("Recentes primeiro", None, Qt.SortOrder.AscendingOrder),
    ("Título A–Z", 0, Qt.SortOrder.AscendingOrder),
    ("Título Z–A", 0, Qt.SortOrder.DescendingOrder),
    ("Autor A–Z", 1, Qt.SortOrder.AscendingOrder),
    ("Ano (mais novo)", 2, Qt.SortOrder.DescendingOrder),
    ("Ano (mais antigo)", 2, Qt.SortOrder.AscendingOrder),
]


class _ListSignals(QObject):
    loaded = Signal(int, list)
    failed = Signal(int, str)


class _ListTask(QRunnable):
    """Consulta o catálogo fora da thread de UI (SQLAlchemy/SQLite aceitam esse uso)."""

    def __init__(self, token: int, service: LibraryService, kwargs: dict) -> None:
        super().__init__()
        self.token = token
        self.service = service
        self.kwargs = kwargs
        self.signals = _ListSignals()

    def _list(self) -> list:
        try:
            return self.service.list_books(**self.kwargs)
        except OperationalError:
            query = str(self.kwargs.get("query") or "")
            if not query:
                raise
            # consulta digitada não é sintaxe FTS5 válida (ex.: "a-b"): tenta como termos literais
            return self.service.list_books(**{**self.kwargs, "query": quote_fts_query(query)})

    @Slot()
    def run(self) -> None:  # pragma: no cover - roda no threadpool
        try:
            rows = self._list()
        except Exception as exc:  # noqa: BLE001 - qualquer falha de leitura vira estado de erro na UI
            self.signals.failed.emit(self.token, str(exc))
            return
        self.signals.loaded.emit(self.token, rows)


def quote_fts_query(text: str) -> str:
    """Transforma texto livre em termos FTS5 entre aspas (evita erro de sintaxe com '-', ':' etc.)."""
    terms = [t.replace('"', '""') for t in text.split() if t]
    return " ".join(f'"{t}"' for t in terms)


class BookGridDelegate(QStyledItemDelegate):
    """Cartão de livro: capa (real ou fallback), título, autor e formato."""

    def __init__(self, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self.cover = QSize(*GRID_COVER_SIZES["Média"])
        self.title_font = sans_font(TYPE.base_pt, bold=True)
        self.meta_font = sans_font(TYPE.small_pt)
        self.store = shared_cover_store()

    def set_cover_size(self, width: int, height: int) -> None:
        self.cover = QSize(width, height)

    def cell_size(self) -> QSize:
        title_h = QFontMetrics(self.title_font).lineSpacing() * 2
        meta_h = QFontMetrics(self.meta_font).lineSpacing()
        return QSize(self.cover.width() + 24, self.cover.height() + title_h + meta_h + 34)

    def sizeHint(self, option: QStyleOptionViewItem, index: QModelIndex) -> QSize:  # type: ignore[override]
        return self.cell_size()

    def paint(self, painter: QPainter, option: QStyleOptionViewItem, index: QModelIndex) -> None:  # type: ignore[override]
        book = index.data(BookRole)
        if not isinstance(book, BookRow):
            return
        painter.save()
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform)
        selected = bool(option.state & QStyle.StateFlag.State_Selected)
        hover = bool(option.state & QStyle.StateFlag.State_MouseOver)
        focus = bool(option.state & QStyle.StateFlag.State_HasFocus)
        card = QRectF(option.rect).adjusted(3, 3, -3, -3)
        if selected or hover:
            painter.setBrush(QColor(COLORS.selected if selected else COLORS.hover))
            pen = QPen(QColor(COLORS.primary), 1.6) if selected else QPen(QColor(COLORS.border))
            if selected and focus:
                pen = QPen(QColor(COLORS.primary), 2.2)
            painter.setPen(pen)
            painter.drawRoundedRect(card, RADII.lg, RADII.lg)

        cw, ch = self.cover.width(), self.cover.height()
        cover_rect = QRect(option.rect.left() + (option.rect.width() - cw) // 2, option.rect.top() + 10, cw, ch)
        pix = self.store.request(book.cover_url)
        if pix is not None and not pix.isNull():
            scaled = pix.scaled(
                cover_rect.size() * pix.devicePixelRatio(),
                Qt.AspectRatioMode.KeepAspectRatio,
                Qt.TransformationMode.SmoothTransformation,
            )
            w = int(scaled.width() / scaled.devicePixelRatio())
            h = int(scaled.height() / scaled.devicePixelRatio())
            target = QRect(cover_rect.left() + (cw - w) // 2, cover_rect.bottom() - h + 1, w, h)
            painter.drawPixmap(target, scaled)
            painter.setBrush(Qt.BrushStyle.NoBrush)
            painter.setPen(QPen(QColor(0, 0, 0, 40), 1))
            painter.drawRoundedRect(QRectF(target).adjusted(0.5, 0.5, -0.5, -0.5), 3, 3)
        else:
            paint_fallback_cover(painter, cover_rect, book.title, book.authors, book.fmt or "")

        fmt = (book.fmt or "").upper()
        if fmt:
            small = sans_font(TYPE.small_pt - 1, bold=True)
            painter.setFont(small)
            fm = QFontMetrics(small)
            bw = fm.horizontalAdvance(fmt) + 12
            badge = QRect(cover_rect.left() + 6, cover_rect.bottom() - 20, bw, 16)
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(QColor(COLORS.accent))
            painter.drawRoundedRect(badge, 8, 8)
            painter.setPen(QColor(COLORS.sidebar))
            painter.drawText(badge, int(Qt.AlignmentFlag.AlignCenter), fmt)

        text_left = option.rect.left() + 12
        text_w = option.rect.width() - 24
        y = cover_rect.bottom() + 8
        painter.setFont(self.title_font)
        painter.setPen(QColor(COLORS.text))
        fm = QFontMetrics(self.title_font)
        for line in elide_lines(book.title or "(sem título)", fm, text_w, 2):
            painter.drawText(QRect(text_left, y, text_w, fm.lineSpacing()), int(Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignVCenter), line)
            y += fm.lineSpacing()
        y = cover_rect.bottom() + 8 + fm.lineSpacing() * 2
        painter.setFont(self.meta_font)
        painter.setPen(QColor(COLORS.text_muted))
        fm2 = QFontMetrics(self.meta_font)
        author = fm2.elidedText(book.authors or "Autor desconhecido", Qt.TextElideMode.ElideRight, text_w)
        painter.drawText(QRect(text_left, y, text_w, fm2.lineSpacing()), int(Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignVCenter), author)
        painter.restore()


class BookTableDelegate(QStyledItemDelegate):
    """Tabela: título em destaque, colunas secundárias atenuadas e formato como etiqueta."""

    def initStyleOption(self, option: QStyleOptionViewItem, index: QModelIndex) -> None:  # type: ignore[override]
        super().initStyleOption(option, index)
        col = index.column()
        if col == 0:
            option.font.setBold(True)
        elif not (option.state & QStyle.StateFlag.State_Selected):
            option.palette.setColor(option.palette.ColorRole.Text, QColor(COLORS.text_muted))

    def paint(self, painter: QPainter, option: QStyleOptionViewItem, index: QModelIndex) -> None:  # type: ignore[override]
        if index.column() != 6:
            super().paint(painter, option, index)
            return
        opt = QStyleOptionViewItem(option)
        text = str(index.data() or "")
        opt.text = ""
        style = opt.widget.style() if opt.widget else QApplication.style()
        style.drawControl(QStyle.ControlElement.CE_ItemViewItem, opt, painter, opt.widget)
        if not text:
            return
        painter.save()
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        font = sans_font(TYPE.small_pt - 1, bold=True)
        painter.setFont(font)
        fm = QFontMetrics(font)
        w = fm.horizontalAdvance(text) + 14
        chip = QRect(option.rect.left() + 8, option.rect.center().y() - 9, w, 18)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor(COLORS.hover if not (option.state & QStyle.StateFlag.State_Selected) else COLORS.surface))
        painter.drawRoundedRect(chip, 9, 9)
        painter.setPen(QColor(COLORS.primary))
        painter.drawText(chip, int(Qt.AlignmentFlag.AlignCenter), text)
        painter.restore()


class StatePanel(QWidget):
    """Estado central da biblioteca: carregando, vazia, sem resultados ou erro."""

    primary_clicked = Signal()

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setObjectName("statePanel")
        outer = QVBoxLayout(self)
        outer.setContentsMargins(40, 20, 40, 20)
        outer.setAlignment(Qt.AlignmentFlag.AlignVCenter)
        self.glyph = QLabel()
        self.glyph.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.title = QLabel()
        self.title.setFont(serif_font(TYPE.display_pt))
        self.title.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.title.setWordWrap(True)
        self.body = QLabel()
        self.body.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.body.setWordWrap(True)
        self.body.setStyleSheet(f"color: {COLORS.text_muted};")
        self.actions = QHBoxLayout()
        self.actions.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.hint = QLabel()
        self.hint.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.hint.setStyleSheet(f"color: {COLORS.text_muted};")
        for w in (self.glyph, self.title, self.body):
            outer.addWidget(w)
        outer.addSpacing(8)
        outer.addLayout(self.actions)
        outer.addSpacing(8)
        outer.addWidget(self.hint)
        self.kind = ""
        self._buttons: list[QPushButton] = []

    def _set(self, kind: str, icon: str, title: str, body: str, hint: str = "") -> None:
        self.kind = kind
        self.glyph.setPixmap(make_icon(icon, COLORS.border_strong, size=48).pixmap(48, 48))
        self.title.setText(title)
        self.body.setText(body)
        self.hint.setText(hint)
        self.hint.setVisible(bool(hint))
        for b in self._buttons:
            self.actions.removeWidget(b)
            b.deleteLater()
        self._buttons.clear()

    def _add_button(self, text: str, slot, primary: bool = False) -> QPushButton:
        btn = QPushButton(text)
        if primary:
            btn.setProperty("variant", "primary")
        btn.clicked.connect(slot)  # type: ignore[attr-defined]
        self.actions.addWidget(btn)
        self._buttons.append(btn)
        return btn

    def show_loading(self) -> None:
        self._set("loading", "book", "Carregando biblioteca…", "Consultando o catálogo local.")

    def show_empty(self, on_upload, on_scan, on_watch) -> None:
        self._set(
            "empty",
            "library",
            "Sua biblioteca está vazia",
            "Importe arquivos EPUB, PDF ou MOBI, ou escaneie uma pasta para começar.",
            "Você também pode arrastar e soltar arquivos nesta janela.",
        )
        self._add_button("Importar arquivos", on_upload, primary=True)
        self._add_button("Executar scan", on_scan)
        self._add_button("Iniciar watcher", on_watch)

    def show_no_results(self, description: str, on_clear) -> None:
        self._set("no_results", "search", "Nenhum livro encontrado", description)
        self._add_button("Limpar busca e filtros", on_clear, primary=True)

    def show_error(self, message: str, on_retry) -> None:
        self._set("error", "review", "Não foi possível carregar a biblioteca", message)
        self._add_button("Tentar novamente", on_retry, primary=True)


class LibraryPage(QWidget):
    request_upload = Signal()
    request_scan = Signal()
    request_watcher = Signal()
    request_clear_filters = Signal()
    open_requested = Signal(int)
    loaded = Signal(int)
    state_changed = Signal(str)

    def __init__(self, service: LibraryService, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.service = service
        self.model = LibraryTableModel()
        self.collection_id: int | None = None
        self.unfiled_only: bool = False
        self.read_status: str | None = None
        self.format_filter: str | None = None
        self.query_text = ""
        self.limit = DEFAULT_LIMIT
        self.last_load_ms: float = 0.0
        self.last_error: str | None = None
        self._all_rows: list[BookRow] = []
        self._rows: list[BookRow] = []
        self._syncing = False
        self._view_mode = "grid"
        self._token = 0
        self._loading = False
        self._pending_select: int | None = None
        self._keep_selection: list[int] = []
        self._started = 0.0
        self._pool = QThreadPool(self)
        self._pool.setMaxThreadCount(1)
        self.store = shared_cover_store()
        self._search_timer = QTimer(self)
        self._search_timer.setSingleShot(True)
        self._search_timer.setInterval(300)
        self._search_timer.timeout.connect(self.refresh)  # type: ignore[attr-defined]
        self._repaint_timer = QTimer(self)
        self._repaint_timer.setSingleShot(True)
        self._repaint_timer.setInterval(60)
        self._repaint_timer.timeout.connect(self._repaint_views)  # type: ignore[attr-defined]
        self.store.cover_ready.connect(self._on_cover_ready)  # type: ignore[attr-defined]
        self._build_ui()
        self.refresh()

    @Slot(str)
    def _on_cover_ready(self, _url: str) -> None:
        self._repaint_timer.start()

    def shutdown(self) -> None:
        self._search_timer.stop()
        self._repaint_timer.stop()
        self._pool.waitForDone(500)

    def closeEvent(self, event) -> None:  # pragma: no cover - GUI
        self.shutdown()
        super().closeEvent(event)

    # ------------------------------------------------------------------ UI
    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(20, 14, 20, 12)
        layout.setSpacing(10)

        header = QHBoxLayout()
        header.setSpacing(8)
        titles = QVBoxLayout()
        titles.setSpacing(0)
        self.title_label = QLabel("Biblioteca")
        self.title_label.setFont(serif_font(TYPE.display_pt, bold=True))
        self.info = QLabel("")
        self.info.setObjectName("infoLabel")
        self.info.setStyleSheet(f"color: {COLORS.text_muted};")
        titles.addWidget(self.title_label)
        titles.addWidget(self.info)
        header.addLayout(titles, 1)

        self.sort_combo = QComboBox()
        self.sort_combo.setToolTip("Ordenar a biblioteca")
        for label, _col, _order in SORT_OPTIONS:
            self.sort_combo.addItem(label)
        self.sort_combo.currentIndexChanged.connect(self._on_sort_combo)  # type: ignore[attr-defined]
        header.addWidget(self.sort_combo)

        self.refresh_btn = QToolButton()
        self.refresh_btn.setText("Atualizar")
        self.refresh_btn.setToolTip("Recarregar a lista (a lista é lida do catálogo local)")
        self.refresh_btn.clicked.connect(self.refresh)  # type: ignore[attr-defined]
        style = QApplication.style()
        if style:
            self.refresh_btn.setIcon(style.standardIcon(style.StandardPixmap.SP_BrowserReload))
        self.refresh_btn.setAutoRaise(True)
        header.addWidget(self.refresh_btn)

        self.view_grid_btn = QToolButton()
        self.view_grid_btn.setIcon(make_icon("grid", COLORS.text_muted, COLORS.primary))
        self.view_grid_btn.setToolTip("Grade de capas (Ctrl+1)")
        self.view_list_btn = QToolButton()
        self.view_list_btn.setIcon(make_icon("list", COLORS.text_muted, COLORS.primary))
        self.view_list_btn.setToolTip("Tabela (Ctrl+2)")
        for btn in (self.view_grid_btn, self.view_list_btn):
            btn.setCheckable(True)
            btn.setAutoRaise(True)
            btn.setIconSize(QSize(20, 20))
            btn.setStyleSheet(
                f"QToolButton {{ border: 1px solid transparent; border-radius: {RADII.md}px; padding: 5px; }}"
                f"QToolButton:hover {{ background: {COLORS.hover}; }}"
                f"QToolButton:checked {{ background: {COLORS.selected}; border-color: {COLORS.border}; }}"
                f"QToolButton:focus {{ border-color: {COLORS.primary}; }}"
            )
        self.view_grid_btn.clicked.connect(lambda: self._set_view_mode("grid"))  # type: ignore[attr-defined]
        self.view_list_btn.clicked.connect(lambda: self._set_view_mode("list"))  # type: ignore[attr-defined]
        header.addWidget(self.view_grid_btn)
        header.addWidget(self.view_list_btn)
        layout.addLayout(header)

        # ---- tabela
        self.table = QTableView()
        self.table.setModel(self.model)
        self.table.setItemDelegate(BookTableDelegate(self.table))
        self.table.setSelectionBehavior(QTableView.SelectionBehavior.SelectRows)
        self.table.setSelectionMode(QTableView.SelectionMode.ExtendedSelection)
        self.table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        header_view = self.table.horizontalHeader()
        header_view.setMinimumSectionSize(40)
        header_view.setSectionResizeMode(QHeaderView.ResizeMode.Interactive)
        header_view.setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        for col, width in {1: 170, 2: 64, 3: 64, 4: 78, 5: 140, 6: 92}.items():
            header_view.resizeSection(col, width)
        header_view.setStretchLastSection(False)
        header_view.setDefaultAlignment(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter)
        self.table.setColumnHidden(7, True)  # caminho do arquivo: ver painel de detalhes
        self.table.setTextElideMode(Qt.TextElideMode.ElideRight)
        self.table.setWordWrap(False)
        self.table.setShowGrid(False)
        self.table.verticalHeader().setVisible(False)
        self.table.verticalHeader().setDefaultSectionSize(38)
        self.table.setAlternatingRowColors(True)
        self.table.setMouseTracking(True)
        self.table.setSortingEnabled(True)
        header_view.setSortIndicator(-1, Qt.SortOrder.AscendingOrder)  # começa na ordem do catálogo (recentes)
        self.model.clear_sort()
        self.table.setVerticalScrollMode(QAbstractItemView.ScrollMode.ScrollPerPixel)
        header_view.sortIndicatorChanged.connect(self._on_header_sort)  # type: ignore[attr-defined]
        self.table.selectionModel().selectionChanged.connect(self._on_table_selection)  # type: ignore[attr-defined]
        self.table.doubleClicked.connect(self._on_open_index)  # type: ignore[attr-defined]

        # ---- grade (virtualizada: QListView + delegate, sem widgets por item)
        self.grid = QListView()
        self.grid.setModel(self.model)
        self.grid.setModelColumn(0)
        self.grid_delegate = BookGridDelegate(self.grid)
        self.grid.setItemDelegate(self.grid_delegate)
        self.grid.setViewMode(QListView.ViewMode.IconMode)
        self.grid.setResizeMode(QListView.ResizeMode.Adjust)
        self.grid.setMovement(QListView.Movement.Static)
        self.grid.setWrapping(True)
        self.grid.setUniformItemSizes(True)
        self.grid.setSpacing(4)
        self.grid.setMouseTracking(True)
        self.grid.setFrameShape(QListView.Shape.NoFrame)
        self.grid.setSelectionMode(QListView.SelectionMode.ExtendedSelection)
        self.grid.setVerticalScrollMode(QAbstractItemView.ScrollMode.ScrollPerPixel)
        self.grid.verticalScrollBar().setSingleStep(40)
        self.grid.setStyleSheet("QListView { background: transparent; border: none; }")
        self.grid.selectionModel().selectionChanged.connect(self._on_grid_selection)  # type: ignore[attr-defined]
        self.grid.doubleClicked.connect(self._on_open_index)  # type: ignore[attr-defined]
        self.grid.activated.connect(self._on_open_index)  # type: ignore[attr-defined]
        self.cover_size_name = "Média"
        self._apply_cover_size("Média")

        self.state = StatePanel()
        self.empty_state = self.state  # alias retrocompatível

        self.view_stack = QStackedWidget()
        self.view_stack.addWidget(self.grid)
        self.view_stack.addWidget(self.table)
        self.view_stack.addWidget(self.state)
        layout.addWidget(self.view_stack, 1)
        self._build_menus()
        self._set_view_mode("grid", refresh_state=False)

    def _build_menus(self) -> None:
        """Menus de filtros e visualização, exibidos pela topbar do shell."""
        self.filter_menu = QMenu("Filtros", self)
        fmt_menu = self.filter_menu.addMenu("Formato")
        self._format_actions: dict[str | None, object] = {}
        from PySide6.QtGui import QActionGroup

        fmt_group = QActionGroup(self)
        fmt_group.setExclusive(True)
        for label, value in (("Todos", None), ("EPUB", "epub"), ("PDF", "pdf"), ("MOBI", "mobi"), ("AZW3", "azw3")):
            action = fmt_menu.addAction(label)
            action.setCheckable(True)
            action.setChecked(value is None)
            fmt_group.addAction(action)
            action.triggered.connect(lambda _c=False, v=value: self.set_format_filter(v))  # type: ignore[attr-defined]
            self._format_actions[value] = action
        self.filter_menu.addSeparator()
        clear = self.filter_menu.addAction("Limpar filtros")
        clear.triggered.connect(self.request_clear_filters.emit)  # type: ignore[attr-defined]

        self.view_menu = QMenu("Visualização", self)
        mode_group = QActionGroup(self)
        self.action_view_grid = self.view_menu.addAction("Grade de capas")
        self.action_view_table = self.view_menu.addAction("Tabela")
        for action in (self.action_view_grid, self.action_view_table):
            action.setCheckable(True)
            mode_group.addAction(action)
        self.action_view_grid.setChecked(True)
        self.action_view_grid.triggered.connect(lambda: self._set_view_mode("grid"))  # type: ignore[attr-defined]
        self.action_view_table.triggered.connect(lambda: self._set_view_mode("list"))  # type: ignore[attr-defined]
        self.view_menu.addSeparator()
        size_menu = self.view_menu.addMenu("Tamanho das capas")
        size_group = QActionGroup(self)
        for name in GRID_COVER_SIZES:
            action = size_menu.addAction(name)
            action.setCheckable(True)
            action.setChecked(name == self.cover_size_name)
            size_group.addAction(action)
            action.triggered.connect(lambda _c=False, n=name: self._apply_cover_size(n))  # type: ignore[attr-defined]
        self.view_menu.addSeparator()
        cols_menu = self.view_menu.addMenu("Colunas da tabela")
        for col, label in ((1, "Autores"), (2, "Ano"), (3, "Páginas"), (4, "Idioma"), (5, "Tags"), (6, "Formato")):
            action = cols_menu.addAction(label)
            action.setCheckable(True)
            action.setChecked(True)
            action.toggled.connect(lambda checked, c=col: self._set_user_column(c, checked))  # type: ignore[attr-defined]
        self._user_hidden_cols: set[int] = set()

    # ------------------------------------------------------------- filtros
    def set_collection_filter(self, collection_id: int | None, unfiled_only: bool = False) -> None:
        self.collection_id = collection_id
        self.unfiled_only = unfiled_only
        self.refresh()

    def set_read_status_filter(self, status: str | None) -> None:
        self.read_status = status or None
        self.refresh()

    def set_format_filter(self, fmt: str | None) -> None:
        self.format_filter = fmt
        action = self._format_actions.get(fmt)
        if action is not None and not action.isChecked():  # type: ignore[attr-defined]
            action.setChecked(True)  # type: ignore[attr-defined]
        self.refresh()

    def set_query(self, text: str) -> None:
        self.query_text = (text or "").strip()
        self._schedule_refresh()

    def set_title(self, text: str) -> None:
        self.title_label.setText(text or "Biblioteca")

    def filters_active(self) -> bool:
        return bool(
            self.query_text
            or self.collection_id is not None
            or self.unfiled_only
            or self.read_status
            or self.format_filter
        )

    def _schedule_refresh(self) -> None:
        self._search_timer.start()

    # ------------------------------------------------------------- carga
    def refresh(self, select_edition_id: int | None = None) -> None:
        """Recarrega em background; a UI segue responsiva e mostra o estado de carga."""
        self._search_timer.stop()
        self._token += 1
        if select_edition_id is not None:
            self._pending_select = int(select_edition_id)
        self._keep_selection = self.selected_edition_ids()
        self._loading = True
        self._started = time.perf_counter()
        if not self._all_rows:
            self.state.show_loading()
            self.view_stack.setCurrentWidget(self.state)
            self.state_changed.emit("loading")
        else:
            self.info.setText("Atualizando…")
        kwargs = {
            "query": self.query_text,
            "collection_id": self.collection_id,
            "unfiled_only": self.unfiled_only,
            "read_status": self.read_status,
            "fmt": self.format_filter,
            "limit": self.limit,
        }
        task = _ListTask(self._token, self.service, kwargs)
        task.signals.loaded.connect(self._on_loaded)  # type: ignore[attr-defined]
        task.signals.failed.connect(self._on_failed)  # type: ignore[attr-defined]
        self._pool.start(task)

    def is_loading(self) -> bool:
        return self._loading

    def wait_idle(self, timeout_ms: int = 15000) -> bool:
        """Processa eventos até a carga terminar (útil em testes e capturas)."""
        deadline = time.perf_counter() + timeout_ms / 1000
        while self._loading and time.perf_counter() < deadline:
            QApplication.processEvents()
            time.sleep(0.005)
        QApplication.processEvents()
        return not self._loading

    def _on_loaded(self, token: int, rows: list) -> None:
        if token != self._token:
            return
        self._loading = False
        self.last_error = None
        self.last_load_ms = (time.perf_counter() - self._started) * 1000
        self._all_rows = rows
        self._apply_rows(rows)
        self.loaded.emit(len(self._rows))

    def _on_failed(self, token: int, message: str) -> None:
        if token != self._token:
            return
        self._loading = False
        self.last_error = message
        self._all_rows = []
        self.model.set_rows([])
        self.info.setText("")
        self.state.show_error(message or "Erro desconhecido ao ler o catálogo.", self.refresh)
        self.view_stack.setCurrentWidget(self.state)
        self.state_changed.emit("error")

    def _apply_rows(self, rows: list[BookRow]) -> None:
        if self.format_filter:
            wanted = self.format_filter.lower()
            rows = [r for r in rows if (r.fmt or "").lower() == wanted]
        self._rows = list(rows)
        self._syncing = True
        try:
            self.model.set_rows(self._rows)
        finally:
            self._syncing = False
        total = len(self._rows)
        if total >= self.limit:
            self.info.setText(f"{total}+ livros (exibindo os primeiros {self.limit})")
        elif total == 1:
            self.info.setText("1 livro")
        else:
            self.info.setText(f"{total} livros")
        self._update_state()
        keep = self._keep_selection
        self._keep_selection = []
        pending, self._pending_select = self._pending_select, None
        if pending is not None:
            self.select_edition(pending)
        elif keep:
            self.select_editions(keep)

    def _update_state(self) -> None:
        if self._rows:
            self.view_stack.setCurrentWidget(self.grid if self._view_mode == "grid" else self.table)
            self.state_changed.emit(self._view_mode)
            return
        if self.filters_active():
            parts = []
            if self.query_text:
                parts.append(f"Nenhum resultado para “{self.query_text}”.")
            else:
                parts.append("Nenhum livro corresponde aos filtros atuais.")
            self.state.show_no_results(" ".join(parts), self.request_clear_filters.emit)
            self.state_changed.emit("no_results")
        else:
            self.state.show_empty(self.request_upload.emit, self.request_scan.emit, self.request_watcher.emit)
            self.state_changed.emit("empty")
        self.view_stack.setCurrentWidget(self.state)

    # --------------------------------------------------------- visualização
    def view_mode(self) -> str:
        return self._view_mode

    def _set_view_mode(self, mode: str, refresh_state: bool = True) -> None:
        self._view_mode = "grid" if mode == "grid" else "list"
        grid = self._view_mode == "grid"
        self.view_grid_btn.setChecked(grid)
        self.view_list_btn.setChecked(not grid)
        self.action_view_grid.setChecked(grid)
        self.action_view_table.setChecked(not grid)
        if refresh_state and not self._loading:
            self._update_state()
        elif self._rows:
            self.view_stack.setCurrentWidget(self.grid if grid else self.table)

    def _apply_cover_size(self, name: str) -> None:
        w, h = GRID_COVER_SIZES.get(name, GRID_COVER_SIZES["Média"])
        self.cover_size_name = name
        self.grid_delegate.set_cover_size(w, h)
        cell = self.grid_delegate.cell_size()
        self.grid.setGridSize(cell)
        self.grid.doItemsLayout()
        self.grid.viewport().update()

    def _repaint_views(self) -> None:
        self.grid.viewport().update()

    def _set_user_column(self, col: int, visible: bool) -> None:
        if visible:
            self._user_hidden_cols.discard(col)
        else:
            self._user_hidden_cols.add(col)
        self._apply_column_visibility()

    def _apply_column_visibility(self) -> None:
        narrow = self.width() < _NARROW_TABLE_WIDTH
        for col in (1, 2, 3, 4, 5, 6):
            hide = col in self._user_hidden_cols or (narrow and col in (3, 4, 5))
            self.table.setColumnHidden(col, hide)

    def resizeEvent(self, event) -> None:  # pragma: no cover - GUI
        super().resizeEvent(event)
        self._apply_column_visibility()

    # ------------------------------------------------------------ ordenação
    def _on_sort_combo(self, index: int) -> None:
        if index < 0:
            return
        _label, col, order = SORT_OPTIONS[index]
        if col is None:
            self.table.horizontalHeader().blockSignals(True)
            self.table.horizontalHeader().setSortIndicator(-1, Qt.SortOrder.AscendingOrder)
            self.table.horizontalHeader().blockSignals(False)
            self.model.clear_sort()  # volta à ordem do catálogo (recentes)
            self.refresh()
            return
        self.table.sortByColumn(col, order)

    def _on_header_sort(self, col: int, order: Qt.SortOrder) -> None:
        for i, (_label, c, o) in enumerate(SORT_OPTIONS):
            if c == col and o == order:
                self.sort_combo.blockSignals(True)
                self.sort_combo.setCurrentIndex(i)
                self.sort_combo.blockSignals(False)
                return
        self.sort_combo.blockSignals(True)
        self.sort_combo.setCurrentIndex(-1)
        self.sort_combo.blockSignals(False)

    # ------------------------------------------------------------- seleção
    @staticmethod
    def _rows_of(selection) -> list[int]:
        """Linhas cobertas por uma seleção, via intervalos (O(intervalos), não O(células))."""
        rows: set[int] = set()
        for rng in selection:
            rows.update(range(rng.top(), rng.bottom() + 1))
        return sorted(rows)

    def selected_edition_ids(self) -> list[int]:
        ids: list[int] = []
        for r in self.selected_rows():
            row = self.model.book_at(r)
            if row:
                ids.append(int(row.edition_id))
        return ids

    def selected_rows(self) -> list[int]:
        return self._rows_of(self.table.selectionModel().selection())

    def select_edition(self, edition_id: int) -> bool:
        return self.select_editions([edition_id], scroll=True)

    def select_editions(self, edition_ids: list[int], scroll: bool = False) -> bool:
        if self._loading:
            if edition_ids:
                self._pending_select = int(edition_ids[0])
            return False
        rows = sorted(r for r in (self.model.row_of(i) for i in edition_ids) if r >= 0)
        if not rows:
            return False
        self._apply_rows_selection(rows)
        if scroll:
            idx = self.model.index(rows[0], 0)
            self.table.scrollTo(idx)
            self.grid.scrollTo(idx)
        return True

    def clear_selection(self) -> None:
        self._apply_rows_selection([])

    def _apply_rows_selection(self, rows: list[int]) -> None:
        self._syncing = True
        try:
            self.table.selectionModel().select(
                self._row_selection(rows, self.model.columnCount() - 1), QItemSelectionModel.SelectionFlag.ClearAndSelect
            )
            self.grid.selectionModel().select(self._row_selection(rows, 0), QItemSelectionModel.SelectionFlag.ClearAndSelect)
            if rows:
                idx = self.model.index(rows[0], 0)
                self.table.selectionModel().setCurrentIndex(idx, QItemSelectionModel.SelectionFlag.NoUpdate)
                self.grid.selectionModel().setCurrentIndex(idx, QItemSelectionModel.SelectionFlag.NoUpdate)
        finally:
            self._syncing = False

    def _row_selection(self, rows: list[int], last_col: int) -> QItemSelection:
        selection = QItemSelection()
        start = prev = None
        for r in rows:
            if start is None:
                start = prev = r
            elif r == prev + 1:  # type: ignore[operator]
                prev = r
            else:
                selection.select(self.model.index(start, 0), self.model.index(prev, last_col))  # type: ignore[arg-type]
                start = prev = r
        if start is not None:
            selection.select(self.model.index(start, 0), self.model.index(prev, last_col))  # type: ignore[arg-type]
        return selection

    def _on_table_selection(self, *_args) -> None:
        if self._syncing:
            return
        rows = self.selected_rows()
        self._syncing = True
        try:
            self.grid.selectionModel().select(self._row_selection(rows, 0), QItemSelectionModel.SelectionFlag.ClearAndSelect)
        finally:
            self._syncing = False

    def _on_grid_selection(self, *_args) -> None:
        if self._syncing:
            return
        rows = self._rows_of(self.grid.selectionModel().selection())
        self._syncing = True
        try:
            self.table.selectionModel().select(
                self._row_selection(rows, self.model.columnCount() - 1), QItemSelectionModel.SelectionFlag.ClearAndSelect
            )
        finally:
            self._syncing = False

    def _on_open_index(self, index: QModelIndex) -> None:
        if not index.isValid():
            return
        book = self.model.book_at(index.row())
        if book:
            self.open_requested.emit(int(book.edition_id))

    def keyPressEvent(self, event) -> None:  # pragma: no cover - GUI
        if event.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter):
            ids = self.selected_edition_ids()
            if ids:
                self.open_requested.emit(ids[0])
                return
        super().keyPressEvent(event)
