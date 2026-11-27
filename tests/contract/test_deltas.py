import base64
import json
import os
import signal
import socket
import sqlite3
import subprocess
import time
from pathlib import Path

import httpx
import pytest
from conftest import BIN, TOKEN
from test_api import epub
from websockets.exceptions import InvalidStatus
from websockets.sync.client import connect


def basic(user='reader', password='R3ading!Catalog#938'):
    return {'Authorization': 'Basic ' + base64.b64encode(f'{user}:{password}'.encode()).decode()}


def wait_until(predicate, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.05)
    pytest.fail('Condição não observada dentro do prazo')


@pytest.mark.parametrize('host', ['[::1]garbage', '[::1]:bad', '127.0.0.1:0', '127.0.0.1:65536', 'user@localhost', 'localhost/path', '127.0.0.1:1'])
def test_invalid_host_before_http_and_ws(server, host):
    with server() as (client, _, _):
        assert client.get('/health', headers={'Host': host}).status_code == 403
        # A real HTTP Upgrade request; rejection must precede 101.
        response = client.get('/ws/status', headers={'Host': host, 'Connection': 'Upgrade', 'Upgrade': 'websocket', 'Sec-WebSocket-Version': '13', 'Sec-WebSocket-Key': 'dGhlIHNhbXBsZSBub25jZQ=='})
        assert response.status_code == 403


@pytest.mark.parametrize('proxy', [False, True])
def test_origin_transport_syntax_and_allowlist(server, proxy):
    extra = {'MAI_CORS_ORIGINS': 'https://reader.example'}
    if proxy:
        extra.update(MAI_BEHIND_TLS_PROXY='1', MAI_ALLOWED_HOSTS='127.0.0.1,localhost,[::1]')
    with server(extra) as (client, _, _):
        host = client.base_url.netloc.decode()
        scheme = 'https' if proxy else 'http'
        wrong = 'http' if proxy else 'https'
        for origin in [f'{scheme}://{host}/path', f'{scheme}://{host}/', f'{scheme}://user@{host}', f'{scheme}://{host}?q=x', f'{scheme}://{host}#x', f'{wrong}://{host}', 'https://reader.example/path', 'null']:
            assert client.get('/system/config', headers={'Origin': origin}).status_code == 403, origin
        for origin in [f'{scheme}://{host}', 'https://reader.example']:
            response = client.get('/system/config', headers={'Origin': origin})
            assert response.status_code == 200, response.text
        port = client.base_url.port
        for authority in [f'localhost:{port}', f'[::1]:{port}']:
            assert client.get('/system/config', headers={'Host': authority, 'Origin': f'{scheme}://{authority}'}).status_code == 200
        assert client.get('/system/config', headers={'Host': f'[::1]garbage:{port}'}).status_code == 403


def test_ws_limit_and_release(server):
    with server({'MAI_WS_MAX_CONNECTIONS': '1'}) as (client, _, _):
        url = str(client.base_url).replace('http:', 'ws:').rstrip('/') + '/ws/status'
        headers = {'Authorization': f'Bearer {TOKEN}'}
        with connect(url, additional_headers=headers, close_timeout=1) as ws:
            assert json.loads(ws.recv(timeout=3))['watcher'] == 'stopped'
            with pytest.raises(InvalidStatus) as error, connect(url, additional_headers=headers):
                pytest.fail('Limite ignorado')
            assert error.value.response.status_code == 429
        # Closing handshake is read by the server; capacity returns without waiting for heartbeat.
        with connect(url, additional_headers=headers, close_timeout=1) as ws:
            assert 'queue' in json.loads(ws.recv(timeout=3))


@pytest.mark.parametrize('managed', ['0', '1'])
def test_basic_shared_limit_and_recovery(server, managed):
    with server({'MAI_REQUIRE_AUTH_LOOPBACK': managed, 'MAI_OPDS_USERNAME': 'reader', 'MAI_OPDS_PASSWORD': 'R3ading!Catalog#938'}) as (client, _, _):
        assert client.get('/opds/catalog', headers=basic()).status_code == 200
        for i in range(10):
            route = '/opds/catalog' if i % 2 == 0 else '/opds/file/999'
            response = client.get(route, headers=basic(password='wrong'))
            assert response.status_code == 401
            assert response.json() == {'detail': 'Credenciais inválidas'}
        assert client.get('/opds/catalog', headers=basic()).status_code == 401
        assert client.get('/opds/file/999', headers=basic()).status_code == 401
        assert client.get('/opds/catalog').status_code == 200  # Bearer bypasses Basic backoff.
        time.sleep(5.1)
        assert client.get('/opds/catalog', headers=basic()).status_code == 200
        assert client.get('/opds/file/999', headers=basic()).status_code == 404


def test_proxy_redacts_tasks_organizer_and_disk_errors(server, tmp_path):
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOWED_HOSTS': '127.0.0.1'}) as (client, env, run):
        response = client.post('/import/upload?redact_paths=false', files={'file': ('book.epub', epub())})
        assert response.status_code == 201, response.text
        eid, fid = response.json()['edition_id'], response.json()['file_id']
        response = client.post('/organize/preview?redact_paths=false', json={'root': env['MAI_LIBRARY_DIR']})
        assert response.status_code == 200, response.text
        mid = response.json()['manifest_id']
        assert response.json()['ops']
        assert str(run) not in response.text
        response = client.get(f'/organize/{mid}?redact_paths=false')
        assert response.json()['root'] == '<redacted>'
        assert str(run) not in response.text
        response = client.post('/import/scan?redact_paths=false', json={'paths': [env['MAI_UPLOAD_DIR']]})
        assert response.status_code == 202
        tid = response.json()['task_id']
        wait_until(lambda: client.get(f'/tasks/{tid}').json()['status'] in ('done', 'failed'))
        for route in ['/tasks', f'/tasks/{tid}']:
            response = client.get(route + '?redact_paths=false')
            assert response.status_code == 200
            assert str(run) not in response.text
            assert env['MAI_UPLOAD_DIR'] not in response.text
        outside = tmp_path / 'private-book.epub'
        outside.write_bytes(b'preserve')
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('UPDATE file SET path=? WHERE id=?', (str(outside), fid))
        response = client.delete(f'/books/{eid}?delete_disk=true&redact_paths=false')
        assert response.status_code == 200
        assert response.json()['disk_errors']
        assert str(tmp_path) not in response.text
        assert outside.read_bytes() == b'preserve'


@pytest.mark.parametrize('kind', ['symlink', 'traversal'])
@pytest.mark.parametrize('delete_route', ['files', 'books'])
def test_anchored_download_delete_preserve_external(server, tmp_path, kind, delete_route):
    with server() as (client, env, _):
        response = client.post('/import/upload', files={'file': ('book.epub', epub())})
        assert response.status_code == 201
        eid, fid = response.json()['edition_id'], response.json()['file_id']
        upload = Path(env['MAI_UPLOAD_DIR'])
        external = tmp_path / 'external.epub'
        external.write_bytes(b'unchanged')
        if kind == 'symlink':
            path = upload / 'escape.epub'
            path.symlink_to(external)
        else:
            path = upload / '..' / '..' / external.name
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('UPDATE file SET path=? WHERE id=?', (str(path), fid))
        assert client.get(f'/opds/file/{fid}').status_code == 403
        item = fid if delete_route == 'files' else eid
        response = client.delete(f'/{delete_route}/{item}?delete_disk=true')
        assert response.status_code == 200, response.text
        assert response.json()['disk_errors']
        assert external.read_bytes() == b'unchanged'
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT id FROM file WHERE id=?', (fid,)).fetchone() is None


def test_upload_disconnect_cleanup(server):
    with server() as (client, env, _):
        sock = socket.create_connection(('127.0.0.1', client.base_url.port))
        try:
            sock.sendall((f'POST /import/upload HTTP/1.1\r\nHost: 127.0.0.1:{client.base_url.port}\r\nAuthorization: Bearer {TOKEN}\r\nTransfer-Encoding: chunked\r\nContent-Type: multipart/form-data; boundary=bound\r\n\r\n').encode())
            chunk = b'--bound\r\nContent-Disposition: form-data; name="file"; filename="partial.epub"\r\n\r\n' + b'x' * 10000
            sock.sendall(f'{len(chunk):x}\r\n'.encode() + chunk + b'\r\n')
            wait_until(lambda: bool(list(Path(env['MAI_UPLOAD_DIR']).iterdir())))
        finally:
            sock.close()
        wait_until(lambda: not list(Path(env['MAI_UPLOAD_DIR']).iterdir()))
        assert client.get('/books').json()['total'] == 0


def isolated_env():
    return {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}


def run_cli(name, args, env, cwd):
    result = subprocess.run([str(BIN.with_name(name)), *args], cwd=cwd, env=env,
                            capture_output=True, text=True, check=False, timeout=10)
    assert result.returncode == 0, result.stderr
    logs = [json.loads(line) for line in result.stderr.splitlines()]
    assert logs[0]['event'] == 'process_started'
    assert logs[-1]['event'] == 'process_completed'
    return result


def test_dotenv_five_bins_precedence_and_safe_logs(tmp_path):
    upload, library = tmp_path / 'uploads', tmp_path / 'library'
    upload.mkdir(mode=0o700)
    library.mkdir(mode=0o700)
    database = tmp_path / 'catalog.db'
    dotenv_db = tmp_path / 'dotenv-shadow.db'
    csv = tmp_path / 'books.csv'
    csv.write_text('Book Id,Title,Author\n17,Dotenv Book,Writer\n')
    (tmp_path / '.env').write_text(f'''MAI_DB_PATH={dotenv_db}
MAI_UPLOAD_DIR={upload}
MAI_LIBRARY_DIR={library}
MAI_ALLOWED_SOURCE_ROOTS={upload}
MAI_WATCH_PATHS={upload}
MAI_DISABLE_WATCHER=1
MAI_API_HOST=127.0.0.1
MAI_API_PORT=0
MAI_API_TOKEN={TOKEN}
MAI_BEHIND_TLS_PROXY=1
MAI_ALLOWED_HOSTS=127.0.0.1
MAI_ADMIN_PASSWORD=Private!Pass#8736
MAI_GOOGLE_BOOKS_KEY=PRIVATE_GOOGLE_SENTINEL
MAI_OPENLIBRARY_BASE_URL=http://127.0.0.1:1
MAI_GOOGLEBOOKS_BASE_URL=http://127.0.0.1:1
MAI_BOOKBRAINZ_BASE_URL=http://127.0.0.1:1
MAI_PROVIDER_TIMEOUT=0.1
''')
    env = isolated_env()
    env['MAI_DB_PATH'] = str(database)
    for name, args in [
        ('mai-init-db', ['--create']),
        ('mai-social', ['goodreads', 'import', str(csv)]),
        ('mai-import', []),
        ('mai-organize', ['preview', '--root', str(library), '--sample', '0']),
    ]:
        result = run_cli(name, args, env, tmp_path)
        assert 'PRIVATE_GOOGLE_SENTINEL' not in result.stderr
        assert 'Private!Pass#8736' not in result.stderr
        assert str(tmp_path) not in result.stderr
    assert database.exists()
    assert not dotenv_db.exists()
    with sqlite3.connect(database) as db:
        assert db.execute('SELECT count(*) FROM edition').fetchone()[0] == 1
    # Explicit env overrides .env; command arguments override both host and port.
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env.update(MAI_API_PORT='1', MAI_API_HOST='invalid.example')
    log_path = tmp_path / 'json.log'
    with log_path.open('w+') as log:
        proc = subprocess.Popen([str(BIN), '--host', '127.0.0.1', '--port', str(port)], env=env, cwd=tmp_path, stdout=subprocess.DEVNULL, stderr=log)
        try:
            with httpx.Client(base_url=f'http://127.0.0.1:{port}', headers={'Authorization': f'Bearer {TOKEN}'}) as client:
                def ready():
                    try:
                        return client.get('/health').status_code == 200
                    except httpx.TransportError:
                        return False
                wait_until(ready)
                assert client.get('/system/config').json()['paths_redacted'] is True
        finally:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=5)
        log.seek(0)
        text = log.read()
    entries = [json.loads(line) for line in text.splitlines()]
    assert any(entry['event'] == 'api_listening' for entry in entries)
    assert all(str(tmp_path) not in json.dumps(entry) for entry in entries)
    for secret in [TOKEN, 'Private!Pass#8736', 'PRIVATE_GOOGLE_SENTINEL']:
        assert secret not in text
    failed = subprocess.run([str(BIN.with_name('mai-social')), 'goodreads', 'import', '/private/missing.csv'], env=env, cwd=tmp_path, capture_output=True, text=True, check=False)
    assert failed.returncode != 0
    assert json.loads(failed.stderr.splitlines()[-1])['event'] == 'operation_failed'
    assert '/private/missing.csv' not in failed.stderr


def test_books_filter_contract(server):
    with server() as (client, env, _):
        a = client.post('/import/upload', files={'file': ('a.epub', epub())}).json()['edition_id']
        response = client.post('/social/goodreads/import', files={'file': ('b.csv', b'Book Id,Title,Author\n77,Second Book,Other Writer\n')})
        assert response.status_code == 200
        b = next(item['edition']['id'] for item in client.get('/books').json()['items'] if item['edition']['id'] != a)
        assert client.patch(f'/books/{a}', json={'title': 'Primeiro', 'authors': ['Ana Silva'], 'tags': ['rust'], 'language': 'pt', 'pub_year': 2020, 'read_status': 'read', 'identifiers': [{'scheme': 'ISBN13', 'value': '9780441569595'}]}).status_code == 200
        assert client.patch(f'/books/{b}', json={'language': 'en', 'pub_year': 2021}).status_code == 200
        cid = client.post('/collections', json={'name': 'Favoritos'}).json()['id']
        assert client.post(f'/collections/{cid}/items', json={'edition_ids': [a]}).status_code == 200
        for query in ['q=rust', 'author=Ana', 'tag=rust', 'language=pt', 'year=2020', 'read_status=read', f'collection_id={cid}', 'format=epub', 'q=rust&language=pt&year=2020']:
            response = client.get('/books?' + query)
            assert response.status_code == 200, response.text
            assert [item['edition']['id'] for item in response.json()['items']] == [a], query
        response = client.get('/books?unfiled_only=true')
        assert [item['edition']['id'] for item in response.json()['items']] == [b]
        item = client.get('/books?limit=500').json()['items']
        assert len(item) == 2
        assert all(row['edition']['created_at'] for row in item)
        assert next(row for row in item if row['edition']['id'] == a)['edition']['cover_url'] == 'https://covers.openlibrary.org/b/isbn/9780441569595-M.jpg'
        assert client.get('/books?limit=1&offset=1').json()['items'][0] in item
        assert client.get('/books?offset=2').json()['items'] == []
        for query in ['limit=0', 'limit=501', 'offset=-1', 'year=-1']:
            assert client.get('/books?' + query).status_code == 422
        assert Path(env['MAI_DB_PATH']).exists()


def test_ipv6_listener_real(server):
    with server(host='::1') as (client, _, _):
        assert client.get('/health').status_code == 200
        origin = str(client.base_url).rstrip('/')
        assert client.get('/system/config', headers={'Origin': origin}).status_code == 200
        assert client.get('/system/config', headers={'Origin': origin + '/path'}).status_code == 403


def test_task_boot_recovery_real_process(server):
    with server() as (client, env, run):
        port = client.base_url.port
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            tid = db.execute("INSERT INTO task(kind, status, payload_json, attempts) VALUES ('import_scan', 'running', '{\"paths\":[]}', 0)").lastrowid
    with (run / 'recovery.log').open('w') as log:
        proc = subprocess.Popen([str(BIN), '--host', '127.0.0.1', '--port', str(port)], env=env, cwd=run, stdout=log, stderr=log)
        try:
            with httpx.Client(base_url=f'http://127.0.0.1:{port}', headers={'Authorization': f'Bearer {TOKEN}'}, trust_env=False) as client:
                def completed():
                    try:
                        response = client.get(f'/tasks/{tid}')
                        return response.status_code == 200 and response.json()['status'] == 'done'
                    except httpx.TransportError:
                        return False
                wait_until(completed)
                with sqlite3.connect(env['MAI_DB_PATH']) as db:
                    assert db.execute('SELECT status, attempts FROM task WHERE id=?', (tid,)).fetchone() == ('done', 1)
        finally:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=5)


def test_cli_flags_behavior_and_python_surface(tmp_path):
    import re

    from conftest import ROOT

    # Compare the declared public switches, without executing the Python backend.
    for binary, source, prefix in [
        ('mai-init-db', 'db/init.py', []),
        ('mai-import', 'ingest/cli.py', []),
        ('mai-organize', 'organizer/cli.py', []),
        ('mai-social', 'social/cli.py', []),
    ]:
        expected = set(re.findall(r'add_argument\("(--[a-z-]+)"', (ROOT / 'src/mai' / source).read_text()))
        groups = [prefix]
        if binary == 'mai-organize':
            groups = [['preview'], ['apply'], ['rollback'], ['inspect']]
        if binary == 'mai-social':
            groups = [['goodreads', 'import']]
        help_text = ''
        for group in groups:
            result = subprocess.run([str(BIN.with_name(binary)), *group, '--help'], cwd=tmp_path, env=isolated_env(), capture_output=True, text=True, check=False)
            assert result.returncode == 0
            help_text += result.stdout
        assert expected <= set(re.findall(r'--[a-z-]+', help_text))
    upload, library = tmp_path / 'uploads', tmp_path / 'library'
    upload.mkdir(mode=0o700)
    library.mkdir(mode=0o700)
    env = isolated_env()
    env.update(MAI_DB_PATH=str(tmp_path / 'flags.db'), MAI_UPLOAD_DIR=str(upload), MAI_ALLOWED_SOURCE_ROOTS=str(upload), MAI_LIBRARY_DIR=str(library), MAI_DISABLE_WATCHER='1', MAI_PROVIDER_TIMEOUT='0.1', MAI_OPENLIBRARY_BASE_URL='http://127.0.0.1:1', MAI_GOOGLEBOOKS_BASE_URL='http://127.0.0.1:1', MAI_BOOKBRAINZ_BASE_URL='http://127.0.0.1:1')
    schema = tmp_path / 'schema.sql'
    schema.write_text('CREATE TABLE custom_schema_marker(id INTEGER);')
    run_cli('mai-init-db', ['--create', '--schema', str(schema)], env, tmp_path)
    (upload / 'local.epub').write_bytes(epub())
    run_cli('mai-import', ['uploads/local.epub', '--google-key', 'FAKE_TEST_KEY'], env, tmp_path)
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        eid = db.execute('SELECT id FROM edition').fetchone()[0]
        assert db.execute("SELECT name FROM sqlite_master WHERE name='custom_schema_marker'").fetchone()
    run_cli('mai-organize', ['preview', '--root', 'library', '--template', '{title}.{ext}', '--editions', str(eid), '--sample', '1'], env, tmp_path)
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        mid = db.execute('SELECT max(id) FROM organize_manifest').fetchone()[0]
    detail = run_cli('mai-organize', ['inspect', str(mid), '--status', 'planned', '--limit', '1', '--offset', '0'], env, tmp_path)
    assert len(detail.stdout.splitlines()) == 2
    run_cli('mai-organize', ['apply', str(mid), '--status', 'planned', 'failed'], env, tmp_path)
    assert (library / 'Contrato.epub').exists()
    run_cli('mai-organize', ['rollback', str(mid)], env, tmp_path)
    assert (upload / 'local.epub').exists()
    csv = tmp_path / 'flags.csv'
    csv.write_text('Book Id,Title,Author,My Rating,Exclusive Shelf,Bookshelves\n81,Flags,Writer,2,to-read,alpha\n')
    summary = run_cli('mai-social', ['goodreads', 'import', str(csv), '--dry-run'], env, tmp_path)
    assert json.loads(summary.stdout)['created'] == 1
    summary = run_cli('mai-social', ['goodreads', 'import', str(csv), '--skip-missing'], env, tmp_path)
    assert json.loads(summary.stdout)['skipped_missing'] == 1
    run_cli('mai-social', ['goodreads', 'import', str(csv)], env, tmp_path)
    csv.write_text('Book Id,Title,Author,My Rating,Exclusive Shelf,Bookshelves\n81,Flags,Writer,5,read,beta\n')
    run_cli('mai-social', ['goodreads', 'import', str(csv), '--no-read-status', '--no-rating', '--no-tags', '--no-identifiers'], env, tmp_path)
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        assert db.execute("SELECT rating, read_status FROM edition WHERE title='Flags'").fetchone() == (2.0, 'unread')
    run_cli('mai-social', ['goodreads', 'import', str(csv), '--force-read-status', '--overwrite-rating', '--include-bookshelves', '--tag-prefix', 'gr:'], env, tmp_path)
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        assert db.execute("SELECT rating, read_status FROM edition WHERE title='Flags'").fetchone() == (5.0, 'read')
        assert db.execute("SELECT name FROM tag WHERE name='gr:beta'").fetchone()
    # --watch is a real persistent command; interrupt only our process after startup.
    with (tmp_path / 'watch.log').open('w') as log:
        proc = subprocess.Popen([str(BIN.with_name('mai-import')), '--watch', str(upload)], cwd=tmp_path, env=env, stdout=log, stderr=log)
        try:
            time.sleep(0.5)
            assert proc.poll() is None
        finally:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=5)
        assert proc.returncode == 0


def test_proxy_public_authority_and_cors(server):
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOWED_HOSTS': '127.0.0.1,public.example:443', 'MAI_CORS_ORIGINS': 'https://reader.example'}) as (client, _, _):
        response = client.get('/system/config', headers={'Host': 'public.example', 'Origin': 'https://public.example'})
        assert response.status_code == 200, response.text
        assert client.get('/system/config', headers={'Host': 'public.example:443', 'Origin': 'https://public.example'}).status_code == 200
        for headers in [{'Host': 'public.example:444'}, {'Host': 'public.example', 'Origin': 'http://public.example'}, {'Host': 'unlisted.example', 'Origin': 'https://reader.example'}]:
            assert client.get('/system/config', headers=headers).status_code == 403
        response = client.options('/books', headers={'Origin': 'https://reader.example', 'Access-Control-Request-Method': 'PATCH'})
        assert response.status_code == 204
        assert response.headers['access-control-allow-origin'] == 'https://reader.example'
        assert 'access-control-allow-origin' not in client.get('/books').headers
        for route in ['/books', '/opds/catalog']:
            assert client.get(route, headers={'Origin': 'https://evil.example'}).status_code == 403


def test_upload_retains_single_copy_and_replaces_only_missing(server, tmp_path):
    with server() as (client, env, _):
        def upload():
            return client.post('/import/upload', files={'file': ('book.epub', epub())})
        first = upload().json()
        second_response = upload()
        assert second_response.status_code == 201, second_response.text
        second = second_response.json()
        assert first['file_id'] == second['file_id']
        assert first['path'] == second['path']
        root = Path(env['MAI_UPLOAD_DIR'])
        assert list(root.iterdir()) == [Path(first['path'])]
        Path(first['path']).unlink()
        replacement = upload().json()
        assert replacement['file_id'] == first['file_id']
        assert replacement['path'] != first['path']
        assert list(root.iterdir()) == [Path(replacement['path'])]
        external = tmp_path / 'external-private.epub'
        external.write_bytes(b'keep external')
        Path(replacement['path']).unlink()
        Path(replacement['path']).symlink_to(external)
        response = upload()
        assert response.status_code == 403, response.text
        assert list(root.iterdir()) == [Path(replacement['path'])]
        assert external.read_bytes() == b'keep external'
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT path FROM file WHERE id=?', (first['file_id'],)).fetchone()[0] == replacement['path']


def test_cancel_duplicate_upload_no_orphans(server):
    with server() as (client, env, _):
        first_response = client.post('/import/upload', files={'file': ('book.epub', epub())})
        assert first_response.status_code == 201
        first = first_response.json()
        body = b'--bound\r\nContent-Disposition: form-data; name="file"; filename="book.epub"\r\n\r\n' + epub() + b'\r\n--bound--\r\n'
        sock = socket.create_connection(('127.0.0.1', client.base_url.port))
        sock.sendall((f'POST /import/upload HTTP/1.1\r\nHost: 127.0.0.1:{client.base_url.port}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {len(body)}\r\nContent-Type: multipart/form-data; boundary=bound\r\n\r\n').encode() + body)
        sock.close()
        # A barrier upload completes after any detached blocking ingestion; it must also deduplicate.
        response = client.post('/import/upload', files={'file': ('barrier.epub', epub())})
        assert response.status_code == 201, response.text
        assert response.json()['path'] == first['path']
        wait_until(lambda: list(Path(env['MAI_UPLOAD_DIR']).iterdir()) == [Path(first['path'])])
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT count(*), min(path) FROM file').fetchone() == (1, first['path'])
        assert Path(first['path']).read_bytes() == epub()


def test_upload_existing_access_error_is_not_missing(server):
    with server() as (client, env, _):
        first_response = client.post('/import/upload', files={'file': ('book.epub', epub())})
        assert first_response.status_code == 201
        first = first_response.json()
        retained = Path(first['path'])
        retained.chmod(0)
        try:
            response = client.post('/import/upload', files={'file': ('copy.epub', epub())})
            assert response.status_code == 500, response.text
            with sqlite3.connect(env['MAI_DB_PATH']) as db:
                assert db.execute('SELECT path FROM file WHERE id=?', (first['file_id'],)).fetchone()[0] == first['path']
            assert list(Path(env['MAI_UPLOAD_DIR']).iterdir()) == [retained]
        finally:
            retained.chmod(0o600)
        assert retained.read_bytes() == epub()
