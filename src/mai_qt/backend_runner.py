"""Sobe a API local (FastAPI) em segundo plano quando o app Qt abre sem backend.

As páginas Importar, Revisão, Organizador e Tarefas conversam com a API HTTP. Para
`mai-qt` funcionar com um único comando, se a API não responder em um endereço local
iniciamos `uvicorn` como subprocesso (mesmo banco/configuração) e o encerramos ao sair.

Desative com `MAI_QT_AUTOSTART_API=0` (por exemplo, ao usar `make up` / Docker).
"""

from __future__ import annotations

import atexit
import ctypes
import os
import signal
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import urlparse

import httpx

from mai.core.logging import logger

LOCAL_HOSTS = {"127.0.0.1", "localhost"}


def default_api_url() -> str:
    """Mesma regra de `mai_qt.services.BackendClient` (api:8000 dentro do container)."""
    default = "http://api:8000" if Path("/.dockerenv").exists() else "http://127.0.0.1:8000"
    return (os.getenv("MAI_API_URL") or default).rstrip("/")


def api_is_up(base_url: str, timeout: float = 1.0) -> bool:
    """True se `/health` responde 200 com o formato da API do MAI."""
    try:
        resp = httpx.get(f"{base_url}/health", timeout=timeout)
        return resp.status_code == 200 and resp.json().get("status") in {"ok", "degraded"}
    except Exception:
        return False


def _die_with_parent() -> None:  # pragma: no cover - roda no processo filho (Linux)
    """Filho recebe SIGTERM se o app Qt morrer de forma abrupta (evita API órfã)."""
    try:
        ctypes.CDLL("libc.so.6", use_errno=True).prctl(1, signal.SIGTERM)  # PR_SET_PDEATHSIG
    except Exception:
        pass


def _log_path() -> Path:
    from mai.core.config import get_settings

    return get_settings().db_path.parent / "api.log"


def autostart_enabled() -> bool:
    return os.getenv("MAI_QT_AUTOSTART_API", "1").strip().lower() not in {"0", "false", "no", "off"}


class ManagedBackend:
    """Garante uma API acessível; só encerra o que ele mesmo iniciou."""

    def __init__(self, base_url: str | None = None) -> None:
        self.base_url = (base_url or default_api_url()).rstrip("/")
        self.process: subprocess.Popen | None = None
        self.started_by_us = False

    def ensure(self, wait_seconds: float = 15.0) -> bool:
        """Retorna True se a API está acessível ao final."""
        if api_is_up(self.base_url):
            return True
        parsed = urlparse(self.base_url)
        host = parsed.hostname or ""
        if not autostart_enabled() or host not in LOCAL_HOSTS:
            return False
        port = parsed.port or 8000
        env = os.environ.copy()
        env.update({"MAI_API_HOST": "127.0.0.1", "MAI_API_PORT": str(port)})
        if getattr(sys, "frozen", False):
            cmd = [
                sys.executable,
                "--internal-api",
                "--host",
                "127.0.0.1",
                "--port",
                str(port),
            ]
        else:
            cmd = [
                sys.executable,
                "-m",
                "uvicorn",
                "mai.main:app",
                "--host",
                "127.0.0.1",
                "--port",
                str(port),
                "--log-level",
                "warning",
            ]
        log_file = _log_path()
        try:
            log_file.parent.mkdir(parents=True, exist_ok=True)
            # stderr vai para arquivo (nunca PIPE sem leitor: o buffer encheria e travaria a API).
            with open(log_file, "ab") as log:
                self.process = subprocess.Popen(
                    cmd,
                    env=env,
                    stdout=log,
                    stderr=log,
                    preexec_fn=_die_with_parent if sys.platform.startswith("linux") else None,
                )
        except Exception as exc:
            logger.warning("Não foi possível iniciar a API local: %s", exc)
            return False
        self.started_by_us = True
        atexit.register(self.stop)
        deadline = time.monotonic() + wait_seconds
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                logger.warning("API local encerrou ao iniciar (porta %s ocupada?). Veja %s", port, log_file)
                self.process = None
                self.started_by_us = False
                return False
            if api_is_up(self.base_url):
                logger.info("API local iniciada em %s", self.base_url)
                return True
            time.sleep(0.3)
        logger.warning("API local não respondeu em %.0fs; encerrando. Veja %s", wait_seconds, log_file)
        self.stop()
        return False

    def stop(self) -> None:
        proc, self.process = self.process, None
        if not proc or not self.started_by_us:
            return
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
