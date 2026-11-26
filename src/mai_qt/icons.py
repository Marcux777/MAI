"""Ícones de traço desenhados em código (sem arquivos externos, escalam com o DPI)."""

from __future__ import annotations

from collections.abc import Callable
from functools import lru_cache

from PySide6.QtCore import QPointF, QRectF, Qt
from PySide6.QtGui import QColor, QIcon, QPainter, QPainterPath, QPen, QPixmap

_Painter = Callable[[QPainter], None]  # desenham em um quadro 24x24


def _library(p: QPainter) -> None:
    p.drawRoundedRect(QRectF(4, 4, 4, 16), 1, 1)
    p.drawRoundedRect(QRectF(10, 4, 4, 16), 1, 1)
    p.save()
    p.translate(17.5, 12)
    p.rotate(-16)
    p.drawRoundedRect(QRectF(-2, -8, 4, 16), 1, 1)
    p.restore()


def _import(p: QPainter) -> None:
    p.drawLine(QPointF(12, 4), QPointF(12, 15))
    p.drawLine(QPointF(7.5, 10.5), QPointF(12, 15))
    p.drawLine(QPointF(16.5, 10.5), QPointF(12, 15))
    path = QPainterPath(QPointF(4, 15))
    path.lineTo(4, 20)
    path.lineTo(20, 20)
    path.lineTo(20, 15)
    p.drawPath(path)


def _organizer(p: QPainter) -> None:
    path = QPainterPath(QPointF(3.5, 8))
    path.lineTo(3.5, 18.5)
    path.lineTo(20.5, 18.5)
    path.lineTo(20.5, 8)
    path.lineTo(11, 8)
    path.lineTo(9, 5.5)
    path.lineTo(3.5, 5.5)
    path.closeSubpath()
    p.drawPath(path)


def _review(p: QPainter) -> None:
    p.drawEllipse(QRectF(4, 4, 16, 16))
    p.drawLine(QPointF(8, 12.5), QPointF(11, 15.5))
    p.drawLine(QPointF(11, 15.5), QPointF(16.5, 9))


def _tasks(p: QPainter) -> None:
    p.drawLine(QPointF(9, 7), QPointF(20, 7))
    p.drawLine(QPointF(9, 12), QPointF(20, 12))
    p.drawLine(QPointF(9, 17), QPointF(20, 17))
    for y in (7, 12, 17):
        p.drawPoint(QPointF(5, y))


def _metrics(p: QPainter) -> None:
    p.drawLine(QPointF(5, 20), QPointF(5, 13))
    p.drawLine(QPointF(10, 20), QPointF(10, 8))
    p.drawLine(QPointF(15, 20), QPointF(15, 11))
    p.drawLine(QPointF(20, 20), QPointF(20, 4))


def _settings(p: QPainter) -> None:
    p.drawLine(QPointF(4, 8), QPointF(20, 8))
    p.drawLine(QPointF(4, 16), QPointF(20, 16))
    p.setBrush(p.pen().color())
    p.drawEllipse(QRectF(7, 6, 4, 4))
    p.drawEllipse(QRectF(13, 14, 4, 4))


def _search(p: QPainter) -> None:
    p.drawEllipse(QRectF(4.5, 4.5, 10, 10))
    p.drawLine(QPointF(13, 13), QPointF(19.5, 19.5))


def _grid(p: QPainter) -> None:
    for x in (4.5, 13.5):
        for y in (4.5, 13.5):
            p.drawRoundedRect(QRectF(x, y, 6, 6), 1, 1)


def _list(p: QPainter) -> None:
    for y in (6, 12, 18):
        p.drawLine(QPointF(4, y), QPointF(20, y))


def _panel(p: QPainter) -> None:
    p.drawRoundedRect(QRectF(3.5, 5, 17, 14), 2, 2)
    p.drawLine(QPointF(14.5, 5), QPointF(14.5, 19))


def _sidebar(p: QPainter) -> None:
    p.drawRoundedRect(QRectF(3.5, 5, 17, 14), 2, 2)
    p.drawLine(QPointF(9.5, 5), QPointF(9.5, 19))


def _filter(p: QPainter) -> None:
    path = QPainterPath(QPointF(4, 6))
    path.lineTo(20, 6)
    path.lineTo(14, 13)
    path.lineTo(14, 19)
    path.lineTo(10, 17)
    path.lineTo(10, 13)
    path.closeSubpath()
    p.drawPath(path)


def _plus(p: QPainter) -> None:
    p.drawLine(QPointF(12, 5), QPointF(12, 19))
    p.drawLine(QPointF(5, 12), QPointF(19, 12))


def _book(p: QPainter) -> None:
    p.drawRoundedRect(QRectF(6, 3.5, 12, 17), 1.5, 1.5)
    p.drawLine(QPointF(9.5, 3.5), QPointF(9.5, 20.5))


_ICONS: dict[str, _Painter] = {
    "library": _library,
    "import": _import,
    "organizer": _organizer,
    "review": _review,
    "tasks": _tasks,
    "metrics": _metrics,
    "settings": _settings,
    "search": _search,
    "grid": _grid,
    "list": _list,
    "panel": _panel,
    "sidebar": _sidebar,
    "filter": _filter,
    "plus": _plus,
    "book": _book,
}


@lru_cache(maxsize=256)
def _pixmap(name: str, color: str, size: int, scale: float) -> QPixmap:
    pixmap = QPixmap(int(size * scale), int(size * scale))
    pixmap.setDevicePixelRatio(scale)
    pixmap.fill(Qt.GlobalColor.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    pen = QPen(QColor(color), 1.7)
    pen.setCapStyle(Qt.PenCapStyle.RoundCap)
    pen.setJoinStyle(Qt.PenJoinStyle.RoundJoin)
    painter.setPen(pen)
    painter.setBrush(Qt.BrushStyle.NoBrush)
    painter.scale(size / 24.0, size / 24.0)
    _ICONS[name](painter)
    painter.end()
    return pixmap


def make_icon(name: str, color: str = "#223136", active_color: str | None = None, size: int = 20) -> QIcon:
    """Ícone em duas cores (normal/ativo), renderizado em 1x e 2x para telas HiDPI."""
    if name not in _ICONS:
        raise KeyError(f"ícone desconhecido: {name}")
    icon = QIcon()
    for scale in (1.0, 2.0):
        icon.addPixmap(_pixmap(name, color, size, scale), QIcon.Mode.Normal, QIcon.State.Off)
        if active_color:
            icon.addPixmap(_pixmap(name, active_color, size, scale), QIcon.Mode.Selected, QIcon.State.Off)
            icon.addPixmap(_pixmap(name, active_color, size, scale), QIcon.Mode.Normal, QIcon.State.On)
    return icon


def icon_names() -> list[str]:
    return sorted(_ICONS)
