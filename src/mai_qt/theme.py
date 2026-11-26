"""Camada de tema da MAI (Qt Widgets): design tokens + QPalette + QSS seletivo.

Decisão sobre o qt-material: o tema próprio ("Editorial Desktop Library") substitui o
qt-material por padrão. O qt-material injeta um QSS global enorme (padding, cores e
fontes de *todos* os widgets) que conflitaria com sidebar/topbar/delegates próprios.
Quem definir ``MAI_QT_THEME=<arquivo>.xml`` mantém o qt-material (opt-in, legado); nesse
modo só aplicamos as regras escopadas do shell (``#sidebar``, ``#topbar``, ...).

Estratégia de custo: QPalette cobre as cores base (custo zero); o QSS é um único
stylesheet no QApplication (não por widget) e usa seletores por objectName/propriedade;
listas grandes (grade/tabela) são pintadas por delegates, sem QSS por item.
"""

from __future__ import annotations

from dataclasses import dataclass

from PySide6.QtGui import QColor, QFont, QFontDatabase, QPalette
from PySide6.QtWidgets import QApplication

from mai.core.logging import logger


@dataclass(frozen=True)
class Colors:
    background: str = "#F8F9F7"
    sidebar: str = "#17292C"
    primary: str = "#2F7469"
    accent: str = "#D4AA73"
    surface: str = "#FFFFFF"
    text: str = "#223136"
    # derivados
    text_muted: str = "#5F7076"
    border: str = "#DDE3E0"
    border_strong: str = "#C5CECA"
    hover: str = "#EEF3F1"
    selected: str = "#DCEBE7"
    primary_hover: str = "#276156"
    primary_pressed: str = "#1F5047"
    sidebar_hover: str = "#223A3E"
    sidebar_selected: str = "#2B4A4A"
    sidebar_text: str = "#E6EDEA"
    sidebar_muted: str = "#8FA5A3"
    disabled_text: str = "#9AA8A4"
    danger: str = "#B3433A"
    focus: str = "#2F7469"


@dataclass(frozen=True)
class Spacing:
    xs: int = 4
    sm: int = 8
    md: int = 12
    lg: int = 16
    xl: int = 24


@dataclass(frozen=True)
class Radii:
    sm: int = 4
    md: int = 6
    lg: int = 10


@dataclass(frozen=True)
class Typography:
    sans: tuple[str, ...] = ("Inter", "Noto Sans", "Segoe UI", "Helvetica Neue", "DejaVu Sans", "Arial")
    serif: tuple[str, ...] = (
        "Source Serif 4",
        "Source Serif Pro",
        "Georgia",
        "Noto Serif",
        "DejaVu Serif",
        "Times New Roman",
    )
    base_pt: float = 10.0
    small_pt: float = 9.0
    title_pt: float = 15.0
    display_pt: float = 18.0


COLORS = Colors()
SPACING = Spacing()
RADII = Radii()
TYPE = Typography()

# Larguras de referência do shell (px lógicos; o Qt escala por DPI).
SIDEBAR_WIDTH = 232
SIDEBAR_COMPACT_WIDTH = 60
INSPECTOR_WIDTH = 360
COMPACT_BREAKPOINT = 1180
GRID_COVER_SIZES: dict[str, tuple[int, int]] = {
    "Pequena": (88, 132),
    "Média": (116, 174),
    "Grande": (148, 222),
}


def available_families(candidates: tuple[str, ...]) -> list[str]:
    """Famílias da lista instaladas no sistema, na ordem de preferência."""
    installed = {name.casefold() for name in QFontDatabase.families()}
    found = [name for name in candidates if name.casefold() in installed]
    return found or [candidates[-1]]


def sans_font(point_size: float | None = None, bold: bool = False) -> QFont:
    families = available_families(TYPE.sans)
    font = QFont(families[0])
    font.setFamilies(families)
    font.setPointSizeF(point_size or TYPE.base_pt)
    font.setBold(bold)
    return font


def serif_font(point_size: float | None = None, bold: bool = False) -> QFont:
    families = available_families(TYPE.serif)
    font = QFont(families[0])
    font.setFamilies(families)
    font.setPointSizeF(point_size or TYPE.title_pt)
    font.setBold(bold)
    return font


def build_palette(k: Colors = COLORS) -> QPalette:
    palette = QPalette()
    role = QPalette.ColorRole
    palette.setColor(role.Window, QColor(k.background))
    palette.setColor(role.WindowText, QColor(k.text))
    palette.setColor(role.Base, QColor(k.surface))
    palette.setColor(role.AlternateBase, QColor("#F6F9F7"))
    palette.setColor(role.Text, QColor(k.text))
    palette.setColor(role.Button, QColor(k.surface))
    palette.setColor(role.ButtonText, QColor(k.text))
    palette.setColor(role.ToolTipBase, QColor(k.sidebar))
    palette.setColor(role.ToolTipText, QColor(k.sidebar_text))
    palette.setColor(role.Highlight, QColor(k.primary))
    palette.setColor(role.HighlightedText, QColor("#FFFFFF"))
    palette.setColor(role.PlaceholderText, QColor(k.disabled_text))
    palette.setColor(role.Link, QColor(k.primary))
    for r in (role.Text, role.ButtonText, role.WindowText):
        palette.setColor(QPalette.ColorGroup.Disabled, r, QColor(k.disabled_text))
    return palette


def build_shell_qss(k: Colors = COLORS) -> str:
    """Regras escopadas por objectName (seguras também com qt-material)."""
    return f"""
#sidebar {{ background: {k.sidebar}; }}
#sidebar QLabel {{ color: {k.sidebar_text}; background: transparent; }}
#sidebar QLabel#brandMark {{ color: {k.accent}; }}
#sidebar QLabel#brandName {{ color: #FFFFFF; }}
#sidebar QLabel#sectionLabel {{ color: {k.sidebar_muted}; font-size: {TYPE.small_pt - 1}pt; font-weight: 600; }}
#sidebar QTreeWidget, #sidebar QListWidget {{ background: transparent; border: none; color: {k.sidebar_text}; outline: 0; }}
#sidebar QTreeWidget::item, #sidebar QListWidget::item {{ padding: 5px 6px; border-radius: {RADII.sm}px; }}
#sidebar QTreeWidget::item:hover, #sidebar QListWidget::item:hover {{ background: {k.sidebar_hover}; }}
#sidebar QTreeWidget::item:selected, #sidebar QListWidget::item:selected {{ background: {k.sidebar_selected}; color: #FFFFFF; }}
#sidebar QTreeView::branch {{ background: transparent; }}
#sidebar QTreeView::branch:selected {{ background: {k.sidebar_selected}; }}
#sidebar QTreeView::branch:hover {{ background: {k.sidebar_hover}; }}
#sidebar QToolButton {{ color: {k.sidebar_text}; background: transparent; border: 1px solid transparent; border-radius: {RADII.sm}px; padding: 4px; }}
#sidebar QToolButton:hover {{ background: {k.sidebar_hover}; }}
#sidebar QToolButton:focus {{ border-color: {k.accent}; }}
#sidebar QTreeWidget:focus, #sidebar QListWidget:focus {{ border: none; }}
#sidebar QScrollBar:vertical {{ background: transparent; width: 8px; margin: 0; }}
#sidebar QScrollBar::handle:vertical {{ background: {k.sidebar_selected}; border-radius: 4px; min-height: 24px; }}
#topbar {{ background: {k.surface}; border-bottom: 1px solid {k.border}; }}
#topbar QLineEdit#globalSearch {{ background: {k.background}; border: 1px solid {k.border}; border-radius: {RADII.lg}px; padding: 7px 12px; selection-background-color: {k.primary}; }}
#topbar QLineEdit#globalSearch:focus {{ border: 1px solid {k.primary}; background: {k.surface}; }}
#topbar QToolButton {{ background: transparent; border: 1px solid transparent; border-radius: {RADII.md}px; padding: 6px 8px; color: {k.text}; }}
#topbar QToolButton:hover {{ background: {k.hover}; }}
#topbar QToolButton:checked {{ background: {k.selected}; border-color: {k.border}; }}
#topbar QToolButton:focus {{ border: 1px solid {k.primary}; }}
#topbar QToolButton::menu-indicator {{ image: none; width: 0; }}
#topbar QPushButton#primaryButton {{ background: {k.primary}; color: #FFFFFF; border: 1px solid {k.primary}; border-radius: {RADII.md}px; padding: 7px 14px; font-weight: 600; }}
#topbar QPushButton#primaryButton:hover {{ background: {k.primary_hover}; }}
#topbar QPushButton#primaryButton:pressed {{ background: {k.primary_pressed}; }}
#topbar QPushButton#primaryButton:focus {{ border: 2px solid {k.accent}; }}
#topbar QLabel#taskIndicator {{ color: {k.primary}; background: {k.selected}; border-radius: 10px; padding: 3px 10px; font-weight: 600; }}
#inspector {{ background: {k.surface}; border-left: 1px solid {k.border}; }}
#inspector QTabBar::tab {{ padding: 6px 7px; font-size: {TYPE.small_pt}pt; }}
#inspector QLabel#inspectorMuted {{ color: {k.text_muted}; }}
#inspector QLabel#chip {{ background: {k.hover}; color: {k.text}; border: 1px solid {k.border}; border-radius: 9px; padding: 1px 8px; font-size: {TYPE.small_pt}pt; }}
#inspector QLabel#chipAccent {{ background: {k.accent}; color: {k.sidebar}; border-radius: 9px; padding: 1px 8px; font-size: {TYPE.small_pt}pt; font-weight: 600; }}
#contextToolbar {{ background: {k.background}; border: none; border-bottom: 1px solid {k.border}; spacing: 4px; padding: 3px 8px; }}
#contextToolbar QToolButton {{ background: transparent; border: 1px solid transparent; border-radius: {RADII.sm}px; padding: 4px 8px; color: {k.text}; }}
#contextToolbar QToolButton:hover {{ background: {k.hover}; border-color: {k.border}; }}
#contextToolbar QToolButton:disabled {{ color: {k.disabled_text}; }}
#contextToolbar QToolButton:focus {{ border-color: {k.primary}; }}
"""


def build_app_qss(k: Colors = COLORS) -> str:
    """QSS global enxuto, aplicado uma vez no QApplication."""
    return f"""
QToolTip {{ background: {k.sidebar}; color: {k.sidebar_text}; border: 1px solid {k.sidebar_selected}; padding: 4px 6px; }}
QMainWindow, QDialog {{ background: {k.background}; }}
QStatusBar {{ background: {k.background}; color: {k.text_muted}; border-top: 1px solid {k.border}; }}
QLineEdit, QTextEdit, QPlainTextEdit, QComboBox, QSpinBox {{ background: {k.surface}; border: 1px solid {k.border_strong}; border-radius: {RADII.sm}px; padding: 4px 8px; selection-background-color: {k.primary}; }}
QLineEdit:focus, QTextEdit:focus, QPlainTextEdit:focus, QComboBox:focus, QSpinBox:focus {{ border: 1px solid {k.primary}; }}
QLineEdit:disabled, QComboBox:disabled {{ background: {k.hover}; color: {k.disabled_text}; }}
QLineEdit:read-only {{ background: {k.hover}; }}
QComboBox::drop-down {{ border: none; width: 22px; }}
QComboBox QAbstractItemView {{ background: {k.surface}; border: 1px solid {k.border_strong}; selection-background-color: {k.selected}; selection-color: {k.text}; outline: 0; }}
QPushButton {{ background: {k.surface}; color: {k.text}; border: 1px solid {k.border_strong}; border-radius: {RADII.md}px; padding: 6px 12px; }}
QPushButton:hover {{ background: {k.hover}; }}
QPushButton:pressed {{ background: {k.selected}; }}
QPushButton:checked {{ background: {k.selected}; border-color: {k.primary}; }}
QPushButton:focus {{ border: 1px solid {k.primary}; }}
QPushButton:disabled {{ color: {k.disabled_text}; background: {k.hover}; border-color: {k.border}; }}
QPushButton[variant="primary"] {{ background: {k.primary}; color: #FFFFFF; border-color: {k.primary}; font-weight: 600; }}
QPushButton[variant="primary"]:hover {{ background: {k.primary_hover}; }}
QPushButton[variant="primary"]:disabled {{ background: {k.border_strong}; color: #FFFFFF; border-color: {k.border_strong}; }}
QTableView, QTableWidget, QTreeView, QListView {{ background: {k.surface}; alternate-background-color: #F6F9F7; border: 1px solid {k.border}; border-radius: {RADII.md}px; gridline-color: {k.border}; selection-background-color: {k.selected}; selection-color: {k.text}; outline: 0; }}
QTableView::item, QTableWidget::item {{ padding: 4px 8px; }}
QTableView::item:selected, QTableWidget::item:selected {{ background: {k.selected}; color: {k.text}; }}
QHeaderView::section {{ background: {k.background}; color: {k.text_muted}; border: none; border-bottom: 1px solid {k.border}; padding: 6px 8px; font-weight: 600; }}
QHeaderView::section:hover {{ color: {k.text}; }}
QTabWidget::pane {{ border: none; border-top: 1px solid {k.border}; }}
QTabBar::tab {{ background: transparent; color: {k.text_muted}; padding: 7px 12px; border: none; border-bottom: 2px solid transparent; }}
QTabBar::tab:hover {{ color: {k.text}; }}
QTabBar::tab:selected {{ color: {k.primary}; border-bottom: 2px solid {k.primary}; font-weight: 600; }}
QScrollBar:vertical {{ background: transparent; width: 10px; margin: 0; }}
QScrollBar::handle:vertical {{ background: {k.border_strong}; border-radius: 5px; min-height: 28px; }}
QScrollBar::handle:vertical:hover {{ background: {k.sidebar_muted}; }}
QScrollBar:horizontal {{ background: transparent; height: 10px; margin: 0; }}
QScrollBar::handle:horizontal {{ background: {k.border_strong}; border-radius: 5px; min-width: 28px; }}
QScrollBar::add-line, QScrollBar::sub-line {{ width: 0; height: 0; }}
QProgressBar {{ background: {k.hover}; border: 1px solid {k.border}; border-radius: {RADII.sm}px; text-align: center; }}
QProgressBar::chunk {{ background: {k.primary}; border-radius: {RADII.sm}px; }}
QMenu {{ background: {k.surface}; border: 1px solid {k.border_strong}; padding: 4px; }}
QMenu::item {{ padding: 6px 22px 6px 14px; border-radius: {RADII.sm}px; }}
QMenu::item:selected {{ background: {k.selected}; color: {k.text}; }}
QMenu::separator {{ height: 1px; background: {k.border}; margin: 4px 8px; }}
QSplitter::handle {{ background: {k.border}; }}
QSplitter::handle:horizontal {{ width: 1px; }}
QSplitter::handle:hover {{ background: {k.primary}; }}
QGroupBox {{ border: 1px solid {k.border}; border-radius: {RADII.md}px; margin-top: 12px; padding-top: 10px; }}
QGroupBox::title {{ subcontrol-origin: margin; left: 10px; padding: 0 4px; color: {k.text_muted}; }}
{build_shell_qss(k)}
"""


def is_material_theme(theme: str | None) -> bool:
    return str(theme or "").strip().lower().endswith(".xml")


def apply_theme(app: QApplication, theme: str | None = "editorial") -> str:
    """Aplica o tema e devolve o modo efetivo: "editorial", "material" ou "none"."""
    value = str(theme or "").strip().lower()
    if value in {"none", "off", "false", "0"}:
        return "none"
    if is_material_theme(value):
        try:
            from qt_material import apply_stylesheet  # type: ignore

            apply_stylesheet(app, theme=str(theme).strip())
            app.setStyleSheet(app.styleSheet() + build_shell_qss())
            return "material"
        except Exception as exc:  # noqa: BLE001  # pragma: no cover - pacote opcional/tema inválido
            logger.warning("Qt-Material indisponível (%s); usando o tema editorial.", exc)
    app.setStyle("Fusion")
    app.setPalette(build_palette())
    app.setFont(sans_font())
    app.setStyleSheet(build_app_qss())
    return "editorial"
