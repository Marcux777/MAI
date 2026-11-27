import os
import socket
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

import httpx
import pytest

ROOT = Path(__file__).resolve().parents[2]
BIN = Path(os.environ.get('MAI_API_BIN', ROOT / 'rust/target/debug/mai-api'))
TOKEN = '0b4d28c1a9e76f035b9cf48d06e2137a6f825ba1d3e940c86712fd0ab3594e6c'


def create_db(env, cwd=None):
    """A0 (spec §A0, item 1; matriz AC-14): a database is created ONLY by `mai-init-db --create`
    (never implicitly by the other entries). No-op when it already exists."""
    db = Path(env['MAI_DB_PATH'])
    if not db.exists():
        subprocess.run([str(BIN.with_name('mai-init-db')), '--create'], env=env, cwd=cwd or db.parent,
                       check=True, capture_output=True, timeout=30)


@pytest.fixture
def server(tmp_path):
    @contextmanager
    def launch(extra=None, host="127.0.0.1"):
        run = tmp_path / str(time.monotonic_ns())
        run.mkdir(mode=0o700)
        upload = run / 'uploads'
        upload.mkdir(mode=0o700)
        library = run / 'library'
        library.mkdir(mode=0o700)
        with socket.socket(socket.AF_INET6 if ":" in host else socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind((host, 0))
            port = sock.getsockname()[1]
        env = {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}
        env.update(MAI_DB_PATH=str(run / 'test.db'), MAI_UPLOAD_DIR=str(upload),
                   MAI_LIBRARY_DIR=str(library), MAI_ALLOWED_SOURCE_ROOTS=str(upload),
                   MAI_DISABLE_WATCHER='1', MAI_API_TOKEN=TOKEN,
                   MAI_REQUIRE_AUTH_LOOPBACK='1', MAI_PROVIDER_TIMEOUT='0.1',
                   MAI_OPENLIBRARY_BASE_URL='http://127.0.0.1:1',
                   MAI_GOOGLEBOOKS_BASE_URL='http://127.0.0.1:1',
                   MAI_BOOKBRAINZ_BASE_URL='http://127.0.0.1:1')
        env.update(extra or {})
        create_db(env, run)
        with (run / 'server.log').open('w+') as log:
            proc = subprocess.Popen([str(BIN), '--host', host, '--port', str(port)],
                                    env=env, cwd=run, stdout=log, stderr=log)
            uri_host = f'[{host}]' if ':' in host else host
            client = httpx.Client(base_url=f'http://{uri_host}:{port}', timeout=10, trust_env=False,
                                  headers={'Authorization': f'Bearer {TOKEN}'})
            try:
                for _ in range(100):
                    if proc.poll() is not None:
                        log.seek(0)
                        raise AssertionError(log.read())
                    try:
                        if client.get('/health').status_code == 200:
                            break
                    except httpx.TransportError:
                        pass
                    time.sleep(0.05)
                else:
                    raise AssertionError('Servidor não iniciou')
                yield client, env, run
            finally:
                client.close()
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)
    return launch
