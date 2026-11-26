"""Capas: cache em memória, carga sob demanda (thread) e fallback local desenhado."""

from __future__ import annotations

import hashlib
import ipaddress
import os
import socket
from collections import OrderedDict
from pathlib import Path
from urllib.parse import urljoin, urlparse

import httpx
from PySide6.QtCore import (
    QObject,
    QRect,
    QRectF,
    QRunnable,
    QSize,
    Qt,
    QThreadPool,
    Signal,
    Slot,
)
from PySide6.QtGui import QColor, QFont, QFontMetrics, QImage, QPainter, QPixmap

from ..theme import serif_font

_MAX_SOURCE = QSize(480, 720)  # limita memória por capa em cache
_MAX_COVER_BYTES = 5 * 1024 * 1024  # 5 MiB
_MAX_REDIRECTS = 3


def _is_public_ip(ip_str: str) -> bool:
    """Aceita apenas IPs públicos/globais, tratando também IPv4-mapped IPv6."""
    cleaned = ip_str.split("%", 1)[0]
    try:
        ip = ipaddress.ip_address(cleaned)
    except ValueError:
        return False
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped is not None:
        ip = ip.ipv4_mapped
    return not (
        ip.is_private
        or ip.is_loopback
        or ip.is_link_local
        or ip.is_multicast
        or ip.is_reserved
        or ip.is_unspecified
    )


def _validate_remote_url(url: str) -> None:
    parsed = urlparse(url)
    if parsed.scheme.lower() not in {"http", "https"} or not parsed.hostname:
        raise RuntimeError("URL de capa inválida")
    port = parsed.port or (443 if parsed.scheme.lower() == "https" else 80)
    try:
        infos = socket.getaddrinfo(parsed.hostname, port, type=socket.SOCK_STREAM)
    except OSError as exc:
        raise RuntimeError("Falha ao resolver host da capa") from exc
    if not infos:
        raise RuntimeError("Host sem endereço IP")
    for info in infos:
        addr = str(info[4][0])
        if not _is_public_ip(addr):
            raise RuntimeError("Endereço IP não público bloqueado")


def _download_image_bytes(url: str, timeout: float) -> bytes:
    current = url
    for hop in range(_MAX_REDIRECTS + 1):
        _validate_remote_url(current)
        with httpx.stream("GET", current, timeout=timeout, follow_redirects=False) as resp:
            if 300 <= resp.status_code < 400:
                location = resp.headers.get("location")
                if not location or hop >= _MAX_REDIRECTS:
                    raise RuntimeError("Redirecionamento de capa inválido ou excedido")
                current = urljoin(current, location)
                continue
            resp.raise_for_status()
            ctype = (resp.headers.get("content-type") or "").split(";", 1)[0].strip().lower()
            if ctype and not ctype.startswith("image/"):
                raise RuntimeError("Conteúdo não é imagem")
            clen = resp.headers.get("content-length")
            if clen is not None:
                try:
                    if int(clen) > _MAX_COVER_BYTES:
                        raise RuntimeError("Capa excede o limite de 5 MiB")
                except ValueError:
                    pass
            buf = bytearray()
            for chunk in resp.iter_bytes():
                if not chunk:
                    continue
                if len(buf) + len(chunk) > _MAX_COVER_BYTES:
                    raise RuntimeError("Capa excede o limite de 5 MiB")
                buf.extend(chunk)
            return bytes(buf)
    raise RuntimeError("Redirecionamentos excedidos")

# Tons editoriais discretos para as capas de fallback (fundo, detalhe).
_FALLBACK_TONES: list[tuple[str, str]] = [
    ("#2F7469", "#D4AA73"),
    ("#17292C", "#D4AA73"),
    ("#6B4F3A", "#E8D3B0"),
    ("#3E5C76", "#E3EBF2"),
    ("#7A4E5A", "#F1DCE0"),
    ("#4F6B4A", "#E4EDDC"),
]


class _Signals(QObject):
    loaded = Signal(str, QImage)
    failed = Signal(str)


class _LoadTask(QRunnable):
    def __init__(self, url: str, timeout: float) -> None:
        super().__init__()
        self.url = url
        self.timeout = timeout
        self.signals = _Signals()

    @Slot()
    def run(self) -> None:  # pragma: no cover - roda no threadpool
        try:
            if self.url.startswith(("http://", "https://")):
                data = _download_image_bytes(self.url, self.timeout)
                image = QImage.fromData(data)
            elif "://" in self.url and not self.url.startswith("file://"):
                raise RuntimeError("Esquema não suportado")
            else:
                path = Path(self.url.removeprefix("file://"))
                image = QImage(str(path)) if path.is_file() else QImage()
            if image.isNull():
                raise RuntimeError("imagem inválida")
            self.signals.loaded.emit(self.url, image)
        except Exception:  # noqa: BLE001 - rede/arquivo/imagem inválida: só marca a capa como indisponível
            self.signals.failed.emit(self.url)


def remote_covers_enabled() -> bool:
    """MAI_QT_REMOTE_COVERS=0 desliga o download de capas (privacidade/offline/testes)."""
    return os.getenv("MAI_QT_REMOTE_COVERS", "1").strip().lower() not in {"0", "false", "off", "no"}


class CoverStore(QObject):
    """Cache LRU de capas redimensionadas. Nunca bloqueia: pede a imagem em background."""

    cover_ready = Signal(str)

    def __init__(self, max_items: int = 600, timeout: float = 6.0, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self._cache: OrderedDict[str, QPixmap] = OrderedDict()
        self._pending: set[str] = set()
        self._failed: set[str] = set()
        self._max = max_items
        self._timeout = timeout
        # pool próprio e pequeno: capas não competem com o resto da aplicação
        self._pool = QThreadPool(self)
        self._pool.setMaxThreadCount(4)
        self.requests = 0

    def peek(self, url: str | None) -> QPixmap | None:
        if not url:
            return None
        pix = self._cache.get(url)
        if pix is not None:
            self._cache.move_to_end(url)
        return pix

    def request(self, url: str | None) -> QPixmap | None:
        """Devolve a capa se já estiver em cache; senão agenda o carregamento."""
        pix = self.peek(url)
        if pix is not None or not url:
            return pix
        if url.startswith(("http://", "https://")) and not remote_covers_enabled():
            return None
        if url in self._pending or url in self._failed:
            return None
        self._pending.add(url)
        self.requests += 1
        task = _LoadTask(url, self._timeout)
        task.signals.loaded.connect(self._on_loaded)  # type: ignore[attr-defined]
        task.signals.failed.connect(self._on_failed)  # type: ignore[attr-defined]
        self._pool.start(task)
        return None

    def _on_loaded(self, url: str, image: QImage) -> None:
        self._pending.discard(url)
        if image.width() > _MAX_SOURCE.width() or image.height() > _MAX_SOURCE.height():
            image = image.scaled(
                _MAX_SOURCE, Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
            )
        pix = QPixmap.fromImage(image)
        self._cache[url] = pix
        while len(self._cache) > self._max:
            self._cache.popitem(last=False)
        self.cover_ready.emit(url)

    def _on_failed(self, url: str) -> None:
        self._pending.discard(url)
        self._failed.add(url)

    def wait(self, msecs: int = 3000) -> None:
        self._pool.waitForDone(msecs)


_shared: CoverStore | None = None


def shared_cover_store() -> CoverStore:
    global _shared
    if _shared is None:
        _shared = CoverStore()
    return _shared


def _tone_for(title: str) -> tuple[str, str]:
    digest = hashlib.sha1((title or "").encode("utf-8")).digest()
    return _FALLBACK_TONES[digest[0] % len(_FALLBACK_TONES)]


def elide_lines(text: str, fm: QFontMetrics, width: int, lines: int) -> list[str]:
    """Quebra por palavras em até `lines` linhas; a última é elidida com “…”."""
    words = (text or "").split()
    out: list[str] = []
    current = ""
    i = 0
    while i < len(words) and len(out) < lines:
        candidate = f"{current} {words[i]}".strip()
        if fm.horizontalAdvance(candidate) <= width or not current:
            current = candidate
            i += 1
        else:
            out.append(current)
            current = ""
    if current and len(out) < lines:
        out.append(current)
    if i < len(words) and out:
        out[-1] = fm.elidedText(out[-1] + " " + " ".join(words[i:]), Qt.TextElideMode.ElideRight, width)
    return [fm.elidedText(line, Qt.TextElideMode.ElideRight, width) for line in out]


def paint_fallback_cover(painter: QPainter, rect: QRect, title: str, author: str = "", fmt: str = "") -> None:
    """Capa local para livros sem imagem: cor estável por título, título em serifa."""
    bg, fg = _tone_for(title)
    painter.save()
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QColor(bg))
    painter.drawRoundedRect(QRectF(rect), 4, 4)
    # lombada discreta e filete de acento
    painter.setBrush(QColor(0, 0, 0, 38))
    painter.drawRect(QRect(rect.left(), rect.top(), max(4, rect.width() // 16), rect.height()))
    painter.setBrush(QColor(fg))
    painter.drawRect(QRect(rect.left() + rect.width() // 8, rect.top() + int(rect.height() * 0.58), rect.width() // 4, 2))

    pad = max(8, rect.width() // 9)
    text_rect = QRect(rect.left() + pad + rect.width() // 16, rect.top() + pad, rect.width() - 2 * pad - rect.width() // 16, int(rect.height() * 0.5))
    font = serif_font(max(7.0, min(12.0, rect.width() / 12.5)), bold=True)
    painter.setFont(font)
    painter.setPen(QColor("#FFFFFF"))
    fm = QFontMetrics(font)
    max_lines = max(2, text_rect.height() // max(fm.lineSpacing(), 1))
    for n, line in enumerate(elide_lines(_strip_author_noise(title), fm, text_rect.width(), max_lines)):
        painter.drawText(text_rect.left(), text_rect.top() + fm.ascent() + n * fm.lineSpacing(), line)

    if author:
        small = QFont(font)
        small.setBold(False)
        small.setPointSizeF(max(6.0, font.pointSizeF() * 0.72))
        painter.setFont(small)
        painter.setPen(QColor(fg))
        sfm = QFontMetrics(small)
        top = rect.top() + int(rect.height() * 0.64)
        for n, line in enumerate(elide_lines(author, sfm, text_rect.width(), 2)):
            painter.drawText(text_rect.left(), top + sfm.ascent() + n * sfm.lineSpacing(), line)
    painter.restore()


def fallback_pixmap(size: QSize, title: str, author: str = "", fmt: str = "", ratio: float = 1.0) -> QPixmap:
    pix = QPixmap(int(size.width() * ratio), int(size.height() * ratio))
    pix.setDevicePixelRatio(ratio)
    pix.fill(Qt.GlobalColor.transparent)
    painter = QPainter(pix)
    paint_fallback_cover(painter, QRect(0, 0, size.width(), size.height()), title, author, fmt)
    painter.end()
    return pix


def _strip_author_noise(title: str) -> str:
    """Títulos extraídos de PDF às vezes trazem 'Autor: ...' embutido; a capa mostra só o título."""
    head, sep, _tail = (title or "").partition(" Autor:")
    return head if sep and head.strip() else title


def _clip(text: str, limit: int) -> str:
    text = (text or "").strip()
    return text if len(text) <= limit else text[: limit - 1].rstrip() + "…"


__all__ = ["CoverStore", "fallback_pixmap", "paint_fallback_cover", "shared_cover_store"]
