"""Shared helpers for the Slice 4 (REQ16) Rust-side contract tests (N16.3-N16.6).

A missing binary FAILS the test (never skips): R16.10 forbids SKIPPED in tests/contract."""
import json
import os
import socket
import subprocess
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest
from conftest import BIN, ROOT, TOKEN
from conftest import create_db as _create_db

FAKE_BIN = ROOT / 'rust/target/debug/mai-fake-api'
FAILPOINTS_BIN = ROOT / 'rust/target/failpoints/debug/mai-api'
ISBN = '9780306406157'
# N16.5: the only variables a helper (pdftotext, pdftoppm, tesseract) may receive.
HELPER_ENV_ALLOWLIST = {'PATH', 'LANG', 'LC_ALL', 'LC_CTYPE', 'TMPDIR', 'TESSDATA_PREFIX',
                        'OMP_THREAD_LIMIT'}
# Set by /bin/sh itself when the fake helper script runs (not inherited from mai-api).
SHELL_OWN_VARS = {'PWD', 'OLDPWD', 'SHLVL', '_'}


def require_binary(path: Path) -> Path:
    if not path.is_file():
        pytest.fail(f'binário ausente: {path.relative_to(ROOT)} (compile antes do pytest)')
    return path


def run_dir(tmp_path: Path, name: str = 'run') -> Path:
    run = tmp_path / name
    for d in ('', 'uploads', 'library'):
        (run / d).mkdir(mode=0o700, exist_ok=True)
    return run


def api_env(run: Path, **extra: str) -> dict:
    env = {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}
    env.update(MAI_DB_PATH=str(run / 'test.db'), MAI_UPLOAD_DIR=str(run / 'uploads'),
               MAI_LIBRARY_DIR=str(run / 'library'), MAI_ALLOWED_SOURCE_ROOTS=str(run / 'uploads'),
               MAI_DISABLE_WATCHER='1', MAI_API_TOKEN=TOKEN, MAI_REQUIRE_AUTH_LOOPBACK='1',
               MAI_PROVIDER_TIMEOUT='0.1', MAI_OPENLIBRARY_BASE_URL='http://127.0.0.1:1',
               MAI_GOOGLEBOOKS_BASE_URL='http://127.0.0.1:1',
               MAI_BOOKBRAINZ_BASE_URL='http://127.0.0.1:1')
    env.update(extra)
    return env


def events(log: Path) -> list[dict]:
    out = []
    for line in log.read_bytes().decode('utf-8', 'replace').splitlines():
        try:
            value = json.loads(line)
        except ValueError:
            continue
        if isinstance(value, dict):
            out.append(value)
    return out


def event_names(log: Path) -> list[str]:
    return [e.get('event') for e in events(log)]


def tcp_listener(host: str = '127.0.0.1', listen: bool = True) -> socket.socket:
    """What the Qt does (spec REQ16): bind to port 0 WITHOUT SO_REUSEADDR/SO_REUSEPORT, listen."""
    family = socket.AF_INET6 if ':' in host else socket.AF_INET
    sock = socket.socket(family, socket.SOCK_STREAM)
    sock.bind((host, 0))
    if listen:
        sock.listen(16)
    return sock


def spawn(run: Path, argv: list[str], *, env: dict | None = None, pass_fds=(), stdin=subprocess.DEVNULL,
          log_name: str = 'api.log', binary: Path = BIN, create_db: bool = True) -> tuple[subprocess.Popen, Path]:
    """Starts `<binary> <argv>` with a private stderr file and `close_fds=True` (as in MB3).
    A0: the database is first created by `mai-init-db --create` (`create_db=False` where the test
    proves the process refuses before any database exists)."""
    log = run / log_name
    real_env = env if env is not None else api_env(run)
    if create_db and binary != FAKE_BIN and 'MAI_DB_PATH' in real_env:
        _create_db(real_env, run)
    with log.open('wb') as fh:
        proc = subprocess.Popen([str(require_binary(binary)), *argv], env=real_env,
                                cwd=run, stdin=stdin, stdout=subprocess.DEVNULL, stderr=fh,
                                close_fds=True, pass_fds=tuple(pass_fds))
    return proc, log


def spawn_on_fd(run: Path, sock: socket.socket, extra=(), **kw) -> tuple[subprocess.Popen, Path]:
    fd = sock.fileno()
    return spawn(run, ['--listen-fd', str(fd), *extra], pass_fds=(fd,), **kw)


def wait_event(proc: subprocess.Popen, log: Path, name: str, timeout: float = 15) -> dict:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        found = [e for e in events(log) if e.get('event') == name]
        if found:
            return found[0]
        if proc.poll() is not None:
            raise AssertionError(f'saiu com {proc.returncode} antes de {name}: {event_names(log)}')
        time.sleep(0.05)
    raise AssertionError(f'{name} não emitido em {timeout} s')


def stop(proc: subprocess.Popen) -> None:
    if proc.poll() is None:
        proc.kill()
        proc.wait(timeout=10)


def assert_port_taken(port: int, reuse: int | None = None) -> None:
    """A third party cannot bind the port (EADDRINUSE), even asking for SO_REUSE*."""
    third = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        if reuse is not None:
            third.setsockopt(socket.SOL_SOCKET, reuse, 1)
        with pytest.raises(OSError) as err:
            third.bind(('127.0.0.1', port))
        import errno
        assert err.value.errno == errno.EADDRINUSE, err.value
    finally:
        third.close()


def xobject_pdf(text: str) -> bytes:
    """One-page PDF whose only text lives in a Form XObject: the in-process (lopdf) page-text
    reader finds nothing, so the extractor falls back to the `pdftotext` HELPER (the path under
    test in N16.5). Built by hand (no Python backend dependency)."""
    inner = f'BT /F1 18 Tf 72 700 Td ({text}) Tj ET'.encode()
    page_content = b'/Fm1 Do'
    objects = [
        b'<< /Type /Catalog /Pages 2 0 R >>',
        b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
        (b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] '
         b'/Resources << /XObject << /Fm1 4 0 R >> >> /Contents 5 0 R >>'),
        b'<< /Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources << /Font << /F1 6 0 R >> >> '
        b'/Length %d >>\nstream\n' % len(inner) + inner + b'\nendstream',
        b'<< /Length %d >>\nstream\n' % len(page_content) + page_content + b'\nendstream',
        b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    ]
    out = bytearray(b'%PDF-1.4\n')
    offsets = []
    for i, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += b'%d 0 obj\n' % i + body + b'\nendobj\n'
    xref = len(out)
    out += b'xref\n0 %d\n0000000000 65535 f \n' % (len(objects) + 1)
    for off in offsets:
        out += b'%010d 00000 n \n' % off
    out += b'trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n' % (len(objects) + 1, xref)
    return bytes(out)


@contextmanager
def provider_recorder():
    """Local stand-in for a metadata provider: records each request target (path + query) and
    answers `{"docs": []}`. Point `MAI_OPENLIBRARY_BASE_URL` at it to observe which ISBN the
    ingestion extracted (local identifiers are only persisted through a provider candidate)."""
    seen: list[str] = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append(self.path)
            body = b'{"docs": []}'
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f'http://127.0.0.1:{server.server_address[1]}', seen
    finally:
        server.shutdown()
        server.server_close()
