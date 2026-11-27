import io
import os
import subprocess
import zipfile
from pathlib import Path
from xml.etree import ElementTree

import httpx
import pytest
from conftest import BIN, ROOT


def epub():
    data = io.BytesIO()
    with zipfile.ZipFile(data, 'w') as archive:
        archive.writestr(zipfile.ZipInfo('META-INF/container.xml', date_time=(2020, 1, 1, 0, 0, 0)), '<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>')
        archive.writestr(zipfile.ZipInfo('book.opf', date_time=(2020, 1, 1, 0, 0, 0)), '<package xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>Contrato</dc:title><dc:creator>Autor</dc:creator></metadata></package>')
    return data.getvalue()


@pytest.mark.parametrize('token', ['', 'mai-local-token', 'a' * 64, '0123456789abcdef' * 4])
def test_weak_token_boot(tmp_path, token):
    env = {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}
    env.update(MAI_DB_PATH=str(tmp_path / 'safe.db'), MAI_API_TOKEN=token)
    result = subprocess.run([str(BIN), '--port', '0'], env=env, cwd=Path(env["MAI_DB_PATH"]).parent, capture_output=True, timeout=5, check=False)
    assert result.returncode != 0
    assert not (tmp_path / 'safe.db').exists()


def test_boundaries_and_managed_login(server):
    with server() as (client, _, _):
        assert client.get('/health').json() == {'status': 'ok', 'db': 'ok'}
        assert client.get('/books', headers={'Authorization': 'Basic bWFpOm1haQ=='}).status_code == 401
        assert client.get('/books', headers={'Host': 'evil.example'}).status_code == 403
        assert client.get('/system/config', headers={'Origin': 'http://evil.example'}).status_code == 403
        response = client.post('/auth/login', json={'username': 'mai', 'password': 'mai'})
        assert response.status_code == 401
        assert response.json() == {'detail': 'Credenciais inválidas'}
        assert response.headers['cache-control'] == 'no-store'


def test_upload_crud_dedup_stats_opds(server):
    with server() as (client, _, _):
        content = epub()
        a = client.post('/import/upload', files={'file': ('book.epub', content)})
        assert a.status_code == 201, a.text
        b = client.post('/import/upload', files={'file': ('book.epub', content)})
        assert b.status_code == 201, b.text
        assert a.json()['file_id'] == b.json()['file_id']
        eid, fid = a.json()['edition_id'], a.json()['file_id']
        assert client.get(f'/books/{eid}').status_code == 200
        response = client.patch(f'/books/{eid}', json={'title': 'Revisado', 'tags': ['contrato'], 'rating': 4, 'read_status': 'read'})
        assert response.status_code == 200, response.text
        assert client.get('/books?q=contrato').json()['total'] == 1
        assert client.get('/books?limit=501').status_code == 422
        assert len(client.get('/stats').json()) == 27
        assert client.get(f'/opds/file/{fid}').content == content
        feed = client.get('/opds/catalog')
        ElementTree.fromstring(feed.content)
        assert f'/opds/file/{fid}' in feed.text
        assert client.patch('/books/bulk', json={'edition_ids': [eid], 'tags': ['bulk']}).json()['updated'] == 1
        result = client.post('/books/bulk/delete', json={'edition_ids': [eid], 'delete_disk': True})
        assert result.status_code == 200, result.text
        assert result.json()['deleted'] == 1


def test_collections_social_tasks(server):
    with server() as (client, _, _):
        response = client.post('/collections', json={'name': 'Teste'})
        assert response.status_code == 201, response.text
        cid = response.json()['id']
        assert client.patch(f'/collections/{cid}', json={'name': 'Novo'}).status_code == 200
        assert client.get('/collections').json()['items'][0]['name'] == 'Novo'
        assert client.delete(f'/collections/{cid}').status_code == 200
        response = client.post('/social/goodreads/import', files={'file': ('goodreads.csv', b'Title,Author,Book Id\nLivro,Autor,123\n')})
        assert response.status_code == 200, response.text
        assert response.json()['summary']['created'] == 1
        assert client.get('/review-pending').status_code == 200
        assert client.get('/tasks').status_code == 200
        assert client.get('/tasks/999').status_code == 404


def test_streaming_limit_cleanup(server):
    with server({'MAI_MAX_UPLOAD_BYTES': '16'}) as (client, env, _):
        def chunks():
            yield b'--bound\r\nContent-Disposition: form-data; name="file"; filename="x.epub"\r\n\r\n'
            yield b'x' * 100
            yield b'\r\n--bound--\r\n'
        response = client.post('/import/upload', content=chunks(), headers={'Content-Type': 'multipart/form-data; boundary=bound'})
        assert response.status_code == 413, response.text
        assert list(Path(env['MAI_UPLOAD_DIR']).iterdir()) == []


def test_network_redaction_and_opds_isolation(server):
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOWED_HOSTS': '127.0.0.1',
                 'MAI_OPDS_USERNAME': 'reader', 'MAI_OPDS_PASSWORD': 'R3ading!Catalog#938'}) as (client, _, run):
        response = client.get('/system/config?redact_paths=false')
        assert response.json()['paths_redacted'] is True
        assert str(run) not in response.text
        with httpx.Client(base_url=str(client.base_url), auth=('reader', 'R3ading!Catalog#938')) as basic:
            assert basic.get('/opds/catalog').status_code == 200
            assert basic.get('/books').status_code == 401
            assert basic.post('/auth/login', json={'username': 'reader', 'password': 'R3ading!Catalog#938'}).status_code == 401


def test_cli_init_social(tmp_path):
    env = {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}
    env['MAI_DB_PATH'] = str(tmp_path / 'cli.db')
    subprocess.run([str(BIN.with_name('mai-init-db')), '--create'], env=env, cwd=Path(env["MAI_DB_PATH"]).parent, check=True, capture_output=True)
    csv = tmp_path / 'input.csv'
    csv.write_text('Title,Author,Book Id\nLivro,Autor,17\n')
    result = subprocess.run([str(BIN.with_name('mai-social')), 'goodreads', 'import', str(csv)], env=env, cwd=Path(env["MAI_DB_PATH"]).parent, check=True, capture_output=True)
    assert b'"created":1' in result.stdout
    assert ROOT.joinpath('rust/Cargo.toml').is_file()


@pytest.mark.parametrize('extra', [
    {'MAI_OPDS_USERNAME': 'mai', 'MAI_OPDS_PASSWORD': 'mai'},
    {'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ADMIN_PASSWORD': 'mai', 'MAI_API_TOKEN': ''},
    {'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOW_UNRESTRICTED_DELETE_DISK': '1'},
    {'MAI_BEHIND_TLS_PROXY': '1', 'MAI_OPDS_USERNAME': 'reader', 'MAI_OPDS_PASSWORD': 'mai'},
    {'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ADMIN_PASSWORD': 'S3cure!Password#938',
     'MAI_OPDS_USERNAME': 'reader', 'MAI_OPDS_PASSWORD': 'S3cure!Password#938'},
])
def test_boot_security_rejection(server, extra):
    with pytest.raises(AssertionError), server(extra):
        pytest.fail('Configuração insegura aceita')


def test_ws_preupgrade_and_status(server):
    from websockets.exceptions import InvalidStatus
    from websockets.sync.client import connect

    with server() as (client, _, _):
        url = str(client.base_url).replace('http:', 'ws:').rstrip('/') + '/ws/status'
        for headers, suffix, status in [
            ({}, '', 401),
            ({'Authorization': client.headers['Authorization']}, '?token=bad', 401),
            ({'Authorization': client.headers['Authorization'], 'Origin': 'http://evil.example'}, '', 403),
        ]:
            with pytest.raises(InvalidStatus) as error, connect(url + suffix, additional_headers=headers, open_timeout=3):
                pytest.fail('Handshake inseguro aceito')
            assert error.value.response.status_code == status
        with connect(url, additional_headers={'Authorization': client.headers['Authorization']}, open_timeout=3) as ws:
            import json
            snapshot = json.loads(ws.recv(timeout=3))
            assert {'queue', 'running', 'watcher'} <= snapshot.keys()


def test_symlink_scan_and_organize_rejected(server, tmp_path):
    with server() as (client, env, _):
        source = Path(env['MAI_UPLOAD_DIR'])
        outside = tmp_path / 'outside'
        outside.mkdir(mode=0o700)
        (source / 'escape').symlink_to(outside, target_is_directory=True)
        for path in [str(source / 'escape'), str(source / '../outside')]:
            response = client.post('/import/scan', json={'paths': [path]})
            assert response.status_code == 403, response.text
        response = client.post('/organize/preview', json={'root': str(source / 'escape')})
        assert response.status_code == 403, response.text


def test_organize_scan_tasks_and_cli(server):
    import time

    with server() as (client, env, _):
        response = client.post('/import/upload', files={'file': ('book.epub', epub())})
        assert response.status_code == 201, response.text
        uploaded = response.json()
        response = client.post('/organize/preview', json={'root': env['MAI_LIBRARY_DIR'], 'template': '{author}/{title}.{ext}'})
        assert response.status_code == 200, response.text
        mid = response.json()['manifest_id']
        assert client.get(f'/organize/{mid}').status_code == 200
        response = client.post(f'/organize/apply/{mid}?enqueue=false', json={})
        assert response.status_code in (200, 202), response.text
        detail = client.get(f'/books/{uploaded["edition_id"]}').json()
        assert detail['files']
        response = client.post(f'/organize/rollback/{mid}?enqueue=false')
        assert response.status_code in (200, 202), response.text
        response = client.post('/import/scan', json={'paths': [env['MAI_UPLOAD_DIR']]})
        assert response.status_code == 202, response.text
        tid = response.json()['task_id']
        for _ in range(100):
            task = client.get(f'/tasks/{tid}').json()
            if task['status'] in ('done', 'failed'):
                break
            time.sleep(0.05)
        assert task['status'] == 'done', task
        assert client.post('/import/watch', json={'paths': [env['MAI_UPLOAD_DIR']]}).status_code == 200
        assert client.delete('/import/watch').status_code == 200
        for command in [
            ['mai-organize', 'preview', '--root', env['MAI_LIBRARY_DIR']],
            ['mai-organize', 'inspect', str(mid)],
        ]:
            result = subprocess.run([str(BIN.with_name(command[0])), *command[1:]], env=env, cwd=Path(env["MAI_DB_PATH"]).parent, check=False, capture_output=True, timeout=10)
            assert result.returncode == 3 and b'db_locked' in result.stderr
    for command in [
        ['mai-organize', 'preview', '--root', env['MAI_LIBRARY_DIR']],
        ['mai-organize', 'inspect', str(mid)],
    ]:
        result = subprocess.run([str(BIN.with_name(command[0])), *command[1:]], env=env, cwd=Path(env["MAI_DB_PATH"]).parent, check=False, capture_output=True, timeout=10)
        assert result.returncode == 0, result.stderr


def test_provider_fetch_local_mock(server):
    import json
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            payload = {'docs': [{'key': '/works/OL1W', 'title': 'Contrato', 'author_name': ['Autor'], 'first_publish_year': 2020}]}
            data = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *args):
            pass

    mock = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=mock.serve_forever, daemon=True)
    thread.start()
    try:
        with server({'MAI_OPENLIBRARY_BASE_URL': f'http://127.0.0.1:{mock.server_port}'}) as (client, _, _):
            response = client.post('/import/upload', files={'file': ('book.epub', epub())})
            assert response.status_code == 201, response.text
            eid = response.json()['edition_id']
            response = client.post('/providers/fetch', json={'edition_id': eid, 'providers': ['openlibrary']})
            assert response.status_code == 200, response.text
            assert response.json()['candidates']
    finally:
        mock.shutdown()
        mock.server_close()
        thread.join(timeout=3)


def test_files_lookup_delete_and_disk_error_redaction(server, tmp_path):
    import sqlite3

    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOWED_HOSTS': '127.0.0.1'}) as (client, env, run):
        response = client.post('/import/upload', files={'file': ('book.epub', epub())})
        assert response.status_code == 201, response.text
        eid, fid = response.json()['edition_id'], response.json()['file_id']
        response = client.post('/files/attach', json={'edition_id': eid, 'file_id': fid})
        assert response.status_code == 200, response.text
        assert str(run) not in response.text
        response = client.post('/files/attach', json={'edition_id': eid, 'path': str(tmp_path / 'missing.pdf')})
        assert response.status_code == 404
        outside = tmp_path / 'outside.epub'
        outside.write_bytes(b'preserve')
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('UPDATE file SET path=? WHERE id=?', (str(outside), fid))
        assert client.get(f'/opds/file/{fid}').status_code == 403
        response = client.delete(f'/files/{fid}?delete_disk=true')
        assert response.status_code == 200, response.text
        assert response.json()['disk_errors']
        assert str(tmp_path) not in response.text
        assert outside.read_bytes() == b'preserve'
        assert client.get(f'/opds/file/{fid}').status_code == 404


def test_pdf_upload_and_review_resolve(server):
    import json
    import sqlite3

    import fitz

    document = fitz.open()
    document.new_page().insert_text((72, 72), 'Contract PDF')
    content = document.tobytes()
    document.close()
    with server() as (client, env, _):
        response = client.post('/import/upload', files={'file': ('book.pdf', content)})
        assert response.status_code == 201, response.text
        eid, fid = response.json()['edition_id'], response.json()['file_id']
        assert client.get(f'/opds/file/{fid}').content == content
        candidates = json.dumps([{'stage': 'search', 'provider': 'openlibrary', 'score': 0.72, 'title': 'Título Remoto', 'authors': ['Autor Remoto'], 'ids': {}, 'year': 2021}])
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('INSERT OR REPLACE INTO identify_result(edition_id, auto_accepted, top_score, candidates_json) VALUES (?, 0, .72, ?)', (eid, candidates))
        queue = client.get('/review-pending')
        assert queue.status_code == 200, queue.text
        assert queue.json()['total'] == 1
        response = client.post('/review/resolve', json={'edition_id': eid, 'candidate_index': 0})
        assert response.status_code == 200, response.text
        assert response.json()['status'] == 'accepted'
        assert client.get(f'/books/{eid}').json()['edition']['title'] == 'Título Remoto'
