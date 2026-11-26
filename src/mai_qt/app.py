from __future__ import annotations

import argparse
import signal
import sys

from PySide6.QtCore import QTimer
from PySide6.QtWidgets import QApplication

from mai.core.config import get_settings
from mai.core.logging import configure_logging, logger
from mai.db.init import apply_schema

from .backend_runner import ManagedBackend
from .theme import apply_theme
from .widgets.main_window import MainWindow


def _apply_theme(app: QApplication, theme: str | None) -> str:
    """Tema próprio por padrão; qt-material só se MAI_QT_THEME=<arquivo>.xml (ver mai_qt/theme.py)."""
    mode = apply_theme(app, theme)
    if mode == "material":
        logger.info("Tema Qt-Material ativo (%s); estilos escopados do shell mantidos.", theme)
    return mode


def _parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--internal-api", action="store_true")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8000)
    args, _unknown = parser.parse_known_args(argv)
    return args


def main() -> None:
    args = _parse_args(sys.argv[1:])
    settings = get_settings()
    configure_logging(settings.debug)
    if args.internal_api:
        import uvicorn

        from mai.main import app as mai_app

        uvicorn.run(mai_app, host=args.host, port=args.port, log_level="warning")
        return
    apply_schema()
    app = QApplication(sys.argv)
    _apply_theme(app, settings.qt_theme)
    backend = ManagedBackend()
    backend_ok = backend.ensure()
    window = MainWindow()
    window.set_backend_status(backend_ok, backend.base_url, backend.started_by_us)
    window.show()
    # Ctrl+C/SIGTERM encerram o app (e a API iniciada por ele) em vez de ficarem presos no loop do Qt.
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: app.quit())
    wake = QTimer()  # dá chance ao interpretador de tratar sinais enquanto o loop do Qt roda
    wake.start(300)
    wake.timeout.connect(lambda: None)  # type: ignore[attr-defined]
    code = app.exec()
    backend.stop()
    sys.exit(code)
