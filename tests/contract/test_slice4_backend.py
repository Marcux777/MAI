"""Slice 4 (REQ16), Rust side: what the Qt `ManagedBackend` relies on.

- N16.1: with `--port 0` the child reports the port it actually bound in the `api_listening`
  event (stderr JSON), and only that: no host, path or secret.
- N16.2: graceful shutdown is SIGINT: clean exit (0), no partial left, locks released (the same
  database and upload directory can be served again right away)."""
import json
import os
import signal
import socket
import subprocess
import time
from pathlib import Path

import httpx
from conftest import BIN, TOKEN, create_db


def _env(run: Path) -> dict:
    env = {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}
    env.update(MAI_DB_PATH=str(run / 'test.db'), MAI_UPLOAD_DIR=str(run / 'uploads'),
               MAI_LIBRARY_DIR=str(run / 'library'), MAI_ALLOWED_SOURCE_ROOTS=str(run / 'uploads'),
               MAI_DISABLE_WATCHER='1', MAI_API_TOKEN=TOKEN, MAI_REQUIRE_AUTH_LOOPBACK='1',
               MAI_PROVIDER_TIMEOUT='0.1', MAI_OPENLIBRARY_BASE_URL='http://127.0.0.1:1',
               MAI_GOOGLEBOOKS_BASE_URL='http://127.0.0.1:1',
               MAI_BOOKBRAINZ_BASE_URL='http://127.0.0.1:1')
    return env


def _run_dir(tmp_path: Path) -> Path:
    run = tmp_path / 'run'
    for d in ('', 'uploads', 'library'):
        (run / d).mkdir(mode=0o700, exist_ok=True)
    return run


def _events(log: Path) -> list[dict]:
    out = []
    for line in log.read_text().splitlines():
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


def _start(run: Path, port: int = 0, name: str = 'api.log'):
    """Starts `mai-api --host 127.0.0.1 --port <port>` (argv of MB3) with stderr to a file and
    waits for `api_listening`; returns (process, event, log path)."""
    log = run / name
    create_db(_env(run), run)
    with log.open('w') as fh:
        proc = subprocess.Popen([str(BIN), '--host', '127.0.0.1', '--port', str(port)],
                                env=_env(run), cwd=run, stdout=subprocess.DEVNULL, stderr=fh)
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        found = [e for e in _events(log) if e.get('event') == 'api_listening']
        if found:
            return proc, found[0], log
        if proc.poll() is not None:
            raise AssertionError(log.read_text())
        time.sleep(0.05)
    proc.kill()
    raise AssertionError('api_listening not emitted within 15 s')


def _stop(proc, timeout=10) -> int:
    proc.send_signal(signal.SIGINT)
    return proc.wait(timeout=timeout)


def test_api_listening_reports_the_bound_ephemeral_port(tmp_path):
    """N16.1: `--port 0` => the event carries the real port; it answers `/health`; with
    `MAI_API_TOKEN` + `MAI_REQUIRE_AUTH_LOOPBACK=1` the Bearer is required. With a fixed port the
    behaviour is unchanged (same port reported)."""
    run = _run_dir(tmp_path)
    proc, event, log = _start(run, 0)
    try:
        assert set(event) == {'level', 'event', 'port'}, event
        assert event['level'] == 'INFO'
        port = event['port']
        assert isinstance(port, int) and 0 < port < 65536, event
        base = f'http://127.0.0.1:{port}'
        with httpx.Client(base_url=base, timeout=5, trust_env=False) as anon:
            assert anon.get('/health').status_code == 200
            assert anon.get('/system/config').status_code == 401
        with httpx.Client(base_url=base, timeout=5, trust_env=False,
                          headers={'Authorization': f'Bearer {TOKEN}'}) as client:
            assert client.get('/system/config').status_code == 200
    finally:
        assert _stop(proc) == 0
    text = log.read_text()
    assert TOKEN not in text and str(tmp_path) not in text

    # fixed port: unchanged behaviour, the same port is reported
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        fixed = sock.getsockname()[1]
    proc, event, _ = _start(run, fixed, 'fixed.log')
    try:
        assert event == {'level': 'INFO', 'event': 'api_listening', 'port': fixed}
    finally:
        assert _stop(proc) == 0


def test_sigint_shuts_down_cleanly_without_orphans(tmp_path):
    """N16.2: SIGINT (also with an upload in flight) => exit 0, `process_completed`, no `.part`
    left, and the locks (worker flock, staging flock) are released: a new instance on the same
    database and upload directory starts and serves at once."""
    run = _run_dir(tmp_path)
    uploads = run / 'uploads'
    proc, event, log = _start(run, 0)
    port = event['port']
    boundary = 'mai-sigint'
    head = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="s.epub"\r\n'
            'Content-Type: application/epub+zip\r\n\r\n').encode()
    sock = socket.create_connection(('127.0.0.1', port))
    try:
        sock.sendall((f'POST /import/upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n'
                      f'Authorization: Bearer {TOKEN}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\n'
                      'Content-Length: 200000\r\n\r\n').encode() + head + b'PK' * 1000)
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline and not any(n.startswith('.mai-upload-') for n in os.listdir(uploads)):
            time.sleep(0.05)
        assert any(n.startswith('.mai-upload-') for n in os.listdir(uploads)), 'upload not in flight'
        proc.send_signal(signal.SIGINT)
        time.sleep(0.3)
    finally:
        sock.close()  # the in-flight client goes away; graceful shutdown completes
    assert proc.wait(timeout=10) == 0
    events = [e.get('event') for e in _events(log)]
    assert 'process_completed' in events and 'operation_failed' not in events, events
    assert not any(n.startswith('.mai-upload-') for n in os.listdir(uploads)), os.listdir(uploads)

    # locks released: the same database / staging directory is served again immediately
    proc2, event2, log2 = _start(run, 0, 'again.log')
    try:
        with httpx.Client(base_url=f'http://127.0.0.1:{event2["port"]}', timeout=5, trust_env=False) as c:
            assert c.get('/health').status_code == 200
        boot = [e.get('event') for e in _events(log2)]
        assert 'worker_lock_held' not in boot and 'uploads_disabled_staging_unavailable' not in boot, boot
        assert 'db_locked' not in boot, boot
    finally:
        assert _stop(proc2) == 0
