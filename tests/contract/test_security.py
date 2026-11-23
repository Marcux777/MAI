"""Contract tests for the preliminary security findings S-A (upload vs watcher), S-B (physical
delete identity) and S-C (TLS proxy flag with a non-loopback listener)."""
import os
import sqlite3
import threading
import time
from pathlib import Path

import httpx
import pytest
from conftest import TOKEN
from test_review import epub_with


def _file_rows(env):
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        return db.execute('SELECT id, path FROM file').fetchall()


def _live_watcher_baseline(client, env):
    """Starts the watcher and PROVES it is live: a complete ebook dropped into the folder is
    ingested. Returns the catalogue rows at that point (the baseline)."""
    upload = Path(env['MAI_UPLOAD_DIR'])
    assert client.post('/import/watch', json={'paths': [str(upload)]}).status_code == 200
    probe = upload / 'probe_sonda.epub'
    probe.write_bytes(epub_with('Sonda'))
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        rows = _file_rows(env)
        if rows:
            return rows
        time.sleep(0.1)
    raise AssertionError('watcher is not live: probe was not ingested')


def test_slow_upload_is_invisible_to_the_watcher_until_complete(server):
    """S-A: while the upload is in flight the partial file has a name the watcher ignores; the
    complete upload is ingested exactly once."""
    # The fixture disables the watcher by default: enable it for real here.
    with server({'MAI_DISABLE_WATCHER': '0', 'DISABLE_WATCHER': '0'}) as (client, env, _):
        upload = Path(env['MAI_UPLOAD_DIR'])
        baseline = _live_watcher_baseline(client, env)
        preexisting = set(os.listdir(upload))
        data = epub_with('Upload Lento')
        boundary = 'maiBoundary7d1'
        head = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="slow.epub"\r\n'
                'Content-Type: application/epub+zip\r\n\r\n').encode()
        tail = f'\r\n--{boundary}--\r\n'.encode()
        half = len(data) // 2
        in_flight = threading.Event()
        result = {}

        def body():
            yield head
            yield data[:half]
            in_flight.set()
            time.sleep(1.5)  # longer than the watcher debounce
            yield data[half:]
            yield tail

        def send():
            with httpx.Client(base_url=client.base_url, timeout=30, trust_env=False,
                              headers={'Authorization': f'Bearer {TOKEN}'}) as c:
                result['r'] = c.post('/import/upload', content=body(),
                                     headers={'Content-Type': f'multipart/form-data; boundary={boundary}'})

        thread = threading.Thread(target=send)
        thread.start()
        assert in_flight.wait(10)
        seen = set()
        deadline = time.monotonic() + 1.2
        while time.monotonic() < deadline:
            seen.update(os.listdir(upload))
            time.sleep(0.05)
        assert any(n.endswith('.part') for n in seen), seen
        assert not any(n.lower().endswith('.epub') for n in seen - preexisting), f'partial visible to the watcher: {seen}'
        assert _file_rows(env) == baseline, 'partial file must not be ingested'
        thread.join(30)
        assert result['r'].status_code == 201, result['r'].text
        time.sleep(1.0)  # let the watcher see the published file
        rows = _file_rows(env)
        assert len(rows) == len(baseline) + 1, rows  # exactly ONE new record for the upload
        assert not [n for n in os.listdir(upload) if n.endswith('.part')]


def _upload(client, title):
    r = client.post('/import/upload', files={'file': (f'{title}.epub', epub_with(title))})
    assert r.status_code == 201, r.text
    return r.json()['file_id'], r.json()['edition_id']


def test_delete_disk_checks_identity_roots_and_symlinks(server, tmp_path):
    """S-B: nothing is deleted when the catalogued path is outside the roots, is a symlink or no
    longer is the catalogued file; the normal case deletes and updates the catalogue."""
    with server() as (client, env, _):
        outside = tmp_path / 'outside.epub'
        outside.write_bytes(b'preserve')

        def path_of(fid):
            return Path(dict(_file_rows(env))[fid])

        # normal
        fid, _ = _upload(client, 'Normal')
        p = path_of(fid)
        r = client.delete(f'/files/{fid}?delete_disk=true')
        assert r.status_code == 200 and r.json()['deleted_disk'] is True and not r.json()['disk_errors'], r.text
        assert not p.exists()
        assert fid not in dict(_file_rows(env))

        # replaced file (SHA differs from the catalogue)
        fid, _ = _upload(client, 'Trocado')
        p = path_of(fid)
        p.write_bytes(b'someone replaced this file')
        r = client.delete(f'/files/{fid}?delete_disk=true')
        assert r.status_code == 200, r.text
        assert r.json()['deleted_disk'] is False
        assert any('E_IDENTITY_MISMATCH' in e for e in r.json()['disk_errors']), r.text
        assert p.read_bytes() == b'someone replaced this file'

        # symlink in place of the file
        fid, _ = _upload(client, 'Link')
        p = path_of(fid)
        p.unlink()
        p.symlink_to(outside)
        r = client.delete(f'/files/{fid}?delete_disk=true')
        assert r.json()['deleted_disk'] is False and r.json()['disk_errors'], r.text
        assert outside.read_bytes() == b'preserve' and p.is_symlink()

        # catalogue path outside the roots, and a '..' path
        fid, _ = _upload(client, 'Fora')
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('UPDATE file SET path=? WHERE id=?', (str(outside), fid))
        r = client.delete(f'/files/{fid}?delete_disk=true')
        assert r.json()['deleted_disk'] is False and r.json()['disk_errors']
        fid, _ = _upload(client, 'Dots')
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('UPDATE file SET path=? WHERE id=?', (env['MAI_UPLOAD_DIR'] + '/../../' + outside.name, fid))
        r = client.delete(f'/files/{fid}?delete_disk=true')
        assert r.json()['deleted_disk'] is False and r.json()['disk_errors']
        assert outside.read_bytes() == b'preserve'

        # edition delete (book route) applies the same identity check
        fid, eid = _upload(client, 'LivroTrocado')
        p = path_of(fid)
        p.write_bytes(b'changed')
        r = client.delete(f'/books/{eid}?delete_files=true&delete_disk=true')
        assert r.status_code == 200, r.text
        assert r.json()['deleted_disk_files'] == 0
        assert any('E_IDENTITY_MISMATCH' in e for e in r.json()['disk_errors']), r.text
        assert p.read_bytes() == b'changed'


def test_tls_proxy_flag_with_non_loopback_listener_is_refused(server):
    """S-C: the server speaks plain HTTP: the proxy flag is only valid with a loopback listener."""
    with pytest.raises(AssertionError) as excinfo, server({'MAI_BEHIND_TLS_PROXY': '1'}, host='0.0.0.0'):
        pytest.fail('combinação insegura aceita')
    assert 'tls_proxy_requires_loopback_listener' in str(excinfo.value)
    # loopback + proxy keeps working
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOWED_HOSTS': '127.0.0.1'}) as (client, _, _):
        assert client.get('/health').status_code == 200
    # non-loopback WITHOUT proxy and without the explicit private-network exception: refused
    with pytest.raises(AssertionError), server({}, host='0.0.0.0'):
        pytest.fail('listener não-loopback em HTTP puro aceito sem exceção explícita')
    # the explicit private-network exception is validated on its own (unspecified bridge bind ok)
    with server({'MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP': '1', 'MAI_ALLOWED_HOSTS': '0.0.0.0'},
                host='0.0.0.0') as (client, _, run):
        assert client.get('/health').status_code == 200
        assert 'insecure_private_network_http' in (run / 'server.log').read_text()
    # the exception never combines with the proxy declaration
    with pytest.raises(AssertionError) as excinfo, server(
            {'MAI_BEHIND_TLS_PROXY': '1', 'MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP': '1'}, host='0.0.0.0'):
        pytest.fail('proxy + exceção em socket não-loopback aceito')
    assert 'tls_proxy_requires_loopback_listener' in str(excinfo.value)


def test_bulk_delete_and_null_sha_preserve_unproven_files(server):
    """S-B: batch delete applies the same identity rule; a file without catalogue SHA is kept."""
    with server() as (client, env, _):
        fid_ok, eid_ok = _upload(client, 'LoteOk')
        fid_swap, eid_swap = _upload(client, 'LoteTroca')
        fid_null, eid_null = _upload(client, 'LoteSemSha')
        paths = dict(_file_rows(env))
        Path(paths[fid_swap]).write_bytes(b'substitute regular file')
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('UPDATE file SET sha256=NULL WHERE id=?', (fid_null,))
        r = client.post('/books/bulk/delete', json={'edition_ids': [eid_ok, eid_swap, eid_null], 'delete_disk': True})
        assert r.status_code == 200, r.text
        body = r.json()
        assert body['deleted'] == 3 and body['deleted_files'] == 1, body
        assert len(body['disk_errors']) == 2 and all('E_IDENTITY_MISMATCH' in e for e in body['disk_errors'])
        assert not Path(paths[fid_ok]).exists()
        assert Path(paths[fid_swap]).read_bytes() == b'substitute regular file'
        assert Path(paths[fid_null]).exists()


def test_concurrent_deletes_and_uploads_never_remove_a_live_catalogued_file(server):
    """S-B: deletes serialize with ingestion; whatever survives in the catalogue is intact."""
    import hashlib

    with server() as (client, env, _):
        doomed = [_upload(client, f'Del{i}') for i in range(6)]
        errors = []

        def deleter(fid):
            try:
                with httpx.Client(base_url=client.base_url, timeout=30, trust_env=False,
                                  headers={'Authorization': f'Bearer {TOKEN}'}) as c:
                    assert c.delete(f'/files/{fid}?delete_disk=true').status_code == 200
            except (AssertionError, httpx.HTTPError) as exc:  # pragma: no cover
                errors.append(exc)

        def uploader(i):
            try:
                with httpx.Client(base_url=client.base_url, timeout=30, trust_env=False,
                                  headers={'Authorization': f'Bearer {TOKEN}'}) as c:
                    r = c.post('/import/upload', files={'file': (f'new{i}.epub', epub_with(f'Novo{i}'))})
                    assert r.status_code == 201, r.text
            except (AssertionError, httpx.HTTPError) as exc:  # pragma: no cover
                errors.append(exc)

        threads = [threading.Thread(target=deleter, args=(fid,)) for fid, _ in doomed]
        threads += [threading.Thread(target=uploader, args=(i,)) for i in range(6)]
        for t in threads:
            t.start()
        for t in threads:
            t.join(60)
        assert not errors, errors
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            rows = db.execute('SELECT path, sha256 FROM file').fetchall()
        assert len(rows) == 6
        for path, sha in rows:
            assert hashlib.sha256(Path(path).read_bytes()).hexdigest() == sha


def test_cancelled_upload_with_active_watcher_leaves_nothing_behind(server):
    """S-A: the client vanishes mid-upload with the watcher ACTIVE: no partial, no record."""
    import socket

    with server({'MAI_DISABLE_WATCHER': '0', 'DISABLE_WATCHER': '0'}) as (client, env, _):
        upload = Path(env['MAI_UPLOAD_DIR'])
        baseline = _live_watcher_baseline(client, env)
        before = sorted(os.listdir(upload))
        data = epub_with('Cancelado')
        boundary = 'cancelB'
        head = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="c.epub"\r\n'
                'Content-Type: application/epub+zip\r\n\r\n').encode()
        body_len = len(head) + len(data) + len(f'\r\n--{boundary}--\r\n')
        sock = socket.create_connection((client.base_url.host, client.base_url.port), timeout=5)
        sock.sendall((f'POST /import/upload HTTP/1.1\r\nHost: {client.base_url.host}:{client.base_url.port}\r\n'
                      f'Authorization: Bearer {TOKEN}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\n'
                      f'Content-Length: {body_len}\r\n\r\n').encode() + head + data[:len(data) // 2])
        time.sleep(0.8)
        sock.close()  # cancellation
        time.sleep(1.5)
        assert sorted(os.listdir(upload)) == before, os.listdir(upload)
        assert _file_rows(env) == baseline


LEGACY_RESULT = {
    'error': "[Errno 2] No such file or directory: '/home/u/books/x.epub' e C:\\Users\\u\\y.epub",
    'progress': {'current': 1, 'total': 2, 'percent': 50.0, 'message': 'Lendo /srv/lib/z.pdf',
                 'extra': {'path': '/srv/secret/dir'}},
    'summary': {'total': 2, 'note': '/etc/passwd', 'ok': 1},
    'leak': '/var/private/file',
}


def _insert_legacy_task(env, kind='import_scan'):
    import json
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        return db.execute("INSERT INTO task(kind, status, payload_json, result_json, attempts) VALUES (?, 'failed', ?, ?, 0)",
                          (kind, json.dumps({'paths': ['/srv/lib/in.epub'], 'secret': '/etc/shadow'}),
                           json.dumps(LEGACY_RESULT))).lastrowid


def _assert_projected_and_redacted(task):
    text = str(task)
    for leak in ('/home/u', 'C:\\Users', '/srv', '/etc', '/var/private', 'secret'):
        assert leak not in text, (leak, task)
    # final round (Security, c10): redacted responses carry CONTROLLED values, not legacy text
    assert task['result']['error'] == 'task_failed'
    assert 'message' not in task['result']['progress']
    assert 'extra' not in task['result']['progress'] and 'leak' not in task['result']
    assert task['result']['summary'] == {'total': 2, 'ok': 1}
    assert task['payload'] == {'paths': ['in.epub']}


def test_legacy_task_errors_with_embedded_paths_are_projected_and_redacted(server):
    """S-D: loopback WITHOUT Bearer is redacted; proxy + MAI_EXPOSE_FULL_PATHS stays redacted."""
    # loopback default profile, request without credentials
    with server({'MAI_REQUIRE_AUTH_LOOPBACK': '0'}) as (client, env, _):
        tid = _insert_legacy_task(env)
        bare = httpx.Client(base_url=client.base_url, timeout=10, trust_env=False)
        _assert_projected_and_redacted(bare.get(f'/tasks/{tid}').json())
        # the authenticated loopback request keeps the full text but still drops unknown fields
        full = client.get(f'/tasks/{tid}').json()
        assert '/home/u/books/x.epub' in full['result']['error'] and 'leak' not in full['result']
        assert full['result']['progress'].get('extra') is None
    # behind a TLS proxy the full-paths opt-in is ignored
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_EXPOSE_FULL_PATHS': '1', 'MAI_ALLOWED_HOSTS': '127.0.0.1'}) as (client, env, _):
        tid = _insert_legacy_task(env, 'organize_apply')
        task = client.get(f'/tasks/{tid}').json()
        assert '/home/u' not in str(task) and '/srv' not in str(task), task
        assert [t for t in client.get('/tasks').json()['items'] if t['id'] == tid]
    # managed private bridge (explicit exception) may expose full paths on opt-in
    with server({'MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP': '1', 'MAI_EXPOSE_FULL_PATHS': '1',
                 'MAI_ALLOWED_HOSTS': '0.0.0.0'}, host='0.0.0.0') as (client, env, _):
        tid = _insert_legacy_task(env)
        assert '/home/u/books/x.epub' in client.get(f'/tasks/{tid}').json()['result']['error']


def test_multipart_limits_are_explicit_for_upload_and_csv(server):
    """S-G: part count and header sizes are bounded independently of the body ceiling."""
    with server() as (client, env, _):
        many = [(f'junk{i}', (None, b'x')) for i in range(8)] + [('file', ('a.epub', epub_with('Muitas')))]
        r = client.post('/import/upload', files=many)
        assert r.status_code == 413, r.text
        long_name = 'n' * 400 + '.epub'
        r = client.post('/import/upload', files={'file': (long_name, epub_with('NomeLongo'))})
        assert r.status_code == 413, r.text
        r = client.post('/social/goodreads/import', files=[('a', (None, b'x'))] * 8 + [('file', ('l.csv', b'Title,Author\n'))])
        assert r.status_code == 413, r.text
        assert os.listdir(env['MAI_UPLOAD_DIR']) == []
        # still usable afterwards: the slot was released
        r = client.post('/import/upload', files={'file': ('ok.epub', epub_with('Normal'))})
        assert r.status_code == 201, r.text


def test_cancelled_uploads_under_concurrency_release_slots_and_leave_nothing(server):
    """S-G/S-A: many clients vanish mid-upload while others finish; slots are not leaked and no
    partial remains; the surviving uploads are all ingested exactly once."""
    import socket

    with server() as (client, env, _):
        upload = Path(env['MAI_UPLOAD_DIR'])
        boundary = 'cc'
        head = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="c.epub"\r\n'
                'Content-Type: application/epub+zip\r\n\r\n').encode()
        data = epub_with('Cancel')

        def vanish():
            sock = socket.create_connection((client.base_url.host, client.base_url.port), timeout=5)
            total = len(head) + len(data) + 200
            sock.sendall((f'POST /import/upload HTTP/1.1\r\nHost: {client.base_url.host}:{client.base_url.port}\r\n'
                          f'Authorization: Bearer {TOKEN}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\n'
                          f'Content-Length: {total}\r\n\r\n').encode() + head + data[:len(data) // 2])
            time.sleep(0.3)
            sock.close()

        results = []

        def good(i):
            with httpx.Client(base_url=client.base_url, timeout=60, trust_env=False,
                              headers={'Authorization': f'Bearer {TOKEN}'}) as c:
                results.append(c.post('/import/upload', files={'file': (f'g{i}.epub', epub_with(f'Bom{i}'))}).status_code)

        threads = [threading.Thread(target=vanish) for _ in range(10)]
        threads += [threading.Thread(target=good, args=(i,)) for i in range(8)]
        for t in threads:
            t.start()
        for t in threads:
            t.join(90)
        assert results.count(201) == 8, results
        time.sleep(1.0)
        assert not [n for n in os.listdir(upload) if n.endswith('.part')], os.listdir(upload)
        assert len(_file_rows(env)) == 8
        # every slot is free again: more uploads than the semaphore size still go through
        for i in range(6):
            r = client.post('/import/upload', files={'file': (f'z{i}.epub', epub_with(f'Z{i}'))})
            assert r.status_code == 201, r.text
