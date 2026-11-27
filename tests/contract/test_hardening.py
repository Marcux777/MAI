"""Slice 3 hardening round: crash recovery at the S-A / S-B boundaries with a REAL process that
dies without running destructors (`_exit` at a failpoint, equivalent to `kill -9` at a controlled
point) and is restarted on the same data; plus S-E failing closed when the source can't be pinned.

The crash tests need the API built with `--features mai-api/test-failpoints`
(`cargo build -p mai-cli --features mai-api/test-failpoints --target-dir rust/target/failpoints`)
and are skipped, with that reason, when the binary is absent."""
import os
import socket
import sqlite3
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

import httpx
import pytest
from conftest import BIN, ROOT, TOKEN, create_db
from test_review import epub_with

FP_BIN = Path(os.environ.get('MAI_API_FAILPOINTS_BIN',
                             ROOT / 'rust/target/failpoints/debug/mai-api'))
needs_fp = pytest.mark.skipif(not FP_BIN.exists(), reason=f'failpoint build absent: {FP_BIN}')


def _env(run):
    env = {k: v for k, v in os.environ.items() if not k.startswith('MAI_')}
    env.update(MAI_DB_PATH=str(run / 'test.db'), MAI_UPLOAD_DIR=str(run / 'uploads'),
               MAI_LIBRARY_DIR=str(run / 'library'), MAI_ALLOWED_SOURCE_ROOTS=str(run / 'uploads'),
               MAI_DISABLE_WATCHER='1', MAI_API_TOKEN=TOKEN, MAI_REQUIRE_AUTH_LOOPBACK='1',
               MAI_PROVIDER_TIMEOUT='0.1', MAI_OPENLIBRARY_BASE_URL='http://127.0.0.1:1',
               MAI_GOOGLEBOOKS_BASE_URL='http://127.0.0.1:1',
               MAI_BOOKBRAINZ_BASE_URL='http://127.0.0.1:1')
    return env


@contextmanager
def _api(run, binary, extra=None):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env = _env(run)
    env.update(extra or {})
    create_db(env, run)
    log = (run / f'server-{time.monotonic_ns()}.log').open('w+')
    proc = subprocess.Popen([str(binary), '--host', '127.0.0.1', '--port', str(port)],
                            env=env, cwd=run, stdout=log, stderr=log)
    client = httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=10, trust_env=False,
                          headers={'Authorization': f'Bearer {TOKEN}'})
    try:
        for _ in range(200):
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
            raise AssertionError('server did not start')
        yield client, proc, log
    finally:
        client.close()
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)
        log.close()


def _run_dir(tmp_path):
    run = tmp_path / 'run'
    for d in ('', 'uploads', 'library'):
        (run / d).mkdir(mode=0o700, exist_ok=True)
    return run


def _rows(run):
    with sqlite3.connect(run / 'test.db') as db:
        return db.execute('SELECT id, path, sha256 FROM file').fetchall()


def _entries(run):
    return sorted(p.name for p in (run / 'uploads').iterdir())


def _crash(run, point, action):
    """Runs `action(client)` on a server armed to `_exit(86)` at `point`; asserts it died there."""
    with _api(run, FP_BIN, {'MAI_TEST_FAILPOINT': point, 'MAI_TEST_FAILPOINT_ACTION': 'exit'}) as (
            client, proc, _):
        with pytest.raises(httpx.TransportError):
            action(client)
        assert proc.wait(timeout=10) == 86, f'process did not die at {point}'


def _upload(client, title):
    return client.post('/import/upload', files={'file': (f'{title}.epub', epub_with(title))})


def _restart(run):
    """Restarts the normal binary on the same data (boot reconciliation runs)."""
    with _api(run, BIN) as (client, _, log):
        assert client.get('/health').status_code == 200
        log.seek(0)
        return log.read()


# ---------------------------------------------------------------- S-A: upload boundaries ----

@needs_fp
def test_kill_before_publish_leaves_an_orphan_part_that_the_next_boot_removes(tmp_path):
    run = _run_dir(tmp_path)
    _crash(run, 'upload_before_publish', lambda c: _upload(c, 'AntesDePublicar'))
    left = _entries(run)
    assert len(left) == 1 and left[0].startswith('.mai-upload-') and left[0].endswith('.part')
    assert _rows(run) == []
    # a look-alike that is NOT the exact staging name is never touched by the cleanup
    (run / 'uploads' / '.mai-upload-notours.part').write_bytes(b'user file')
    boot_log = _restart(run)
    assert 'orphan_upload_parts_removed' in boot_log
    assert _entries(run) == ['.mai-upload-notours.part'], 'only the exact orphan is removed'
    assert _rows(run) == []


@needs_fp
def test_kill_after_publish_before_catalog_leaves_a_visible_uncatalogued_file(tmp_path):
    """KNOWN GAP (documented): the published file survives (no loss) but is not catalogued by the
    restart; a re-upload of the same content is catalogued once (no duplicate row)."""
    run = _run_dir(tmp_path)
    _crash(run, 'upload_after_publish_before_catalog', lambda c: _upload(c, 'Publicado'))
    left = _entries(run)
    assert len(left) == 1 and left[0].endswith('_Publicado.epub')
    assert _rows(run) == []
    _restart(run)
    assert _entries(run) == left and _rows(run) == [], 'restart does not reconcile it (gap)'
    with _api(run, BIN) as (client, _, _l):
        assert _upload(client, 'Publicado').status_code == 201
    assert len(_rows(run)) == 1
    assert len([n for n in _entries(run) if n.endswith('.epub')]) == 2  # orphan + catalogued


@needs_fp
def test_kill_after_catalog_before_response_keeps_one_record_and_retry_is_deduplicated(tmp_path):
    run = _run_dir(tmp_path)
    _crash(run, 'upload_after_catalog_before_response', lambda c: _upload(c, 'Registrado'))
    rows = _rows(run)
    assert len(rows) == 1 and Path(rows[0][1]).exists()
    assert not [n for n in _entries(run) if n.endswith('.part')]
    _restart(run)
    assert _rows(run) == rows
    # the client never saw the response and retries: deduplicated, no second file kept
    with _api(run, BIN) as (client, _, _l):
        r = _upload(client, 'Registrado')
        assert r.status_code == 201 and r.json()['file_id'] == rows[0][0]
    assert _rows(run) == rows
    assert [n for n in _entries(run) if n.endswith('.epub')] == [Path(rows[0][1]).name]


# ---------------------------------------------------------------- S-B: delete boundaries ----

def _catalogued_file(run):
    with _api(run, FP_BIN) as (client, _, _l):
        r = _upload(client, 'ParaApagar')
        assert r.status_code == 201
    (fid, path, sha), = _rows(run)
    assert sha
    return fid, Path(path)


@needs_fp
def test_kill_after_commit_before_unlink_keeps_the_file_on_disk(tmp_path):
    """KNOWN GAP (documented): the row is gone and the file stays on disk (no loss, no wrong
    delete); the restart does not finish the delete."""
    run = _run_dir(tmp_path)
    fid, path = _catalogued_file(run)
    _crash(run, 'delete_after_commit_before_unlink',
           lambda c: c.delete(f'/files/{fid}?delete_disk=true'))
    assert _rows(run) == [] and path.exists()
    _restart(run)
    assert _rows(run) == [] and path.exists()
    assert not [n for n in _entries(run) if n.startswith('.mai-delete-')]


@needs_fp
def test_kill_after_quarantine_keeps_the_verified_file_under_the_hidden_name(tmp_path):
    """KNOWN GAP (documented): the verified inode is left under `.mai-delete-*.del` (no loss)."""
    run = _run_dir(tmp_path)
    fid, path = _catalogued_file(run)
    content = path.read_bytes()
    _crash(run, 'delete_after_quarantine', lambda c: c.delete(f'/files/{fid}?delete_disk=true'))
    _restart(run)
    hidden = [n for n in _entries(run) if n.startswith('.mai-delete-')]
    assert _rows(run) == [] and not path.exists() and len(hidden) == 1
    assert (run / 'uploads' / hidden[0]).read_bytes() == content


@needs_fp
def test_kill_after_unlink_is_consistent_after_restart(tmp_path):
    run = _run_dir(tmp_path)
    fid, path = _catalogued_file(run)
    _crash(run, 'delete_after_unlink', lambda c: c.delete(f'/files/{fid}?delete_disk=true'))
    _restart(run)
    assert _rows(run) == [] and not path.exists() and _entries(run) == []


# ------------------------------------------------------- S-E: source pin fails closed ----

def test_upload_is_refused_without_a_pinnable_source(server, tmp_path):
    with server({'TMPDIR': str(tmp_path / 'no-such-tmp')}) as (client, env, _run):
        r = client.post('/import/upload', files={'file': ('Pino.epub', epub_with('Pino'))})
        assert r.status_code == 500
        assert 'E_SOURCE_PIN_UNAVAILABLE' in r.text and env['MAI_UPLOAD_DIR'] not in r.text
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT COUNT(*) FROM file').fetchone()[0] == 0
        assert list(Path(env['MAI_UPLOAD_DIR']).iterdir()) == []


# ================================================== final round (Security review of c10) ====

def _slow_upload(client, title, token=TOKEN):
    """Starts an upload and stops in the middle of the file body; returns the open socket."""
    import socket as _s
    boundary = 'mai-final-round'
    data = epub_with(title) + b'\0' * 200_000
    head = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{title}.epub"\r\n'
            'Content-Type: application/epub+zip\r\n\r\n').encode()
    tail = f'\r\n--{boundary}--\r\n'.encode()
    sock = _s.create_connection((client.base_url.host, client.base_url.port))
    sock.sendall((f'POST /import/upload HTTP/1.1\r\nHost: {client.base_url.host}:{client.base_url.port}\r\n'
                  f'Authorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\n'
                  f'Content-Length: {len(head) + len(data) + len(tail)}\r\n\r\n').encode()
                 + head + data[:len(data) // 2])
    return sock


def _parts(folder):
    return sorted(n for n in os.listdir(folder) if n.startswith('.mai-upload-'))


def _wait(pred, timeout=8.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if pred():
            return True
        time.sleep(0.05)
    return False


def test_s_d_redacted_tasks_use_controlled_values_for_legacy_text_and_keys(server):
    """S-D: legacy `error`/`code`/`progress.message` and numeric-map keys never carry directory
    components (paths WITH SPACES included) in loopback-without-Bearer and behind a proxy."""
    import json
    spaced = '/srv/Equipe A/reservado/livro.epub'
    legacy = {
        'error': f"[Errno 2] No such file or directory: '{spaced}'",
        'code': f'falha em {spaced}',
        'progress': {'current': {spaced: 1}, 'total': 2, 'percent': 50.0,
                     'message': f'Processado {spaced}'},
        'summary': {'total': 2, 'ok': 1, spaced: 7, 'nested': {spaced: 1}},
    }
    payload = {'manifest_id': 3, 'statuses': ['planned', spaced], 'extra': {spaced: 1}}

    def insert(env, kind, result):
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            return db.execute("INSERT INTO task(kind, status, payload_json, result_json, attempts) "
                              "VALUES (?, 'failed', ?, ?, 0)",
                              (kind, json.dumps(payload), json.dumps(result))).lastrowid

    def check(task):
        text = json.dumps(task, ensure_ascii=False)
        for part in ('srv', 'Equipe', 'reservado', 'Errno', 'Processado', 'nested'):
            assert part not in text, (part, task)
        res = task['result']
        assert res['error'] == 'task_failed' and res['code'] == 'E_UNKNOWN', res
        assert res['progress'] == {'total': 2, 'percent': 50.0}, res
        assert res['summary'] == {'total': 2, 'ok': 1}, res
        assert task['payload'] == {'manifest_id': 3, 'statuses': ['planned']}, task

    with server({'MAI_REQUIRE_AUTH_LOOPBACK': '0'}) as (client, env, _):
        bare = httpx.Client(base_url=client.base_url, timeout=10, trust_env=False)
        tid = insert(env, 'organize_apply', legacy)
        check(bare.get(f'/tasks/{tid}').json())
        check(next(t for t in bare.get('/tasks').json()['items'] if t['id'] == tid))
        # a sanitized runtime failure keeps its controlled values
        ok = insert(env, 'organize_apply', {'error': 'task_execution_failed', 'code': 'E_IO'})
        res = bare.get(f'/tasks/{ok}').json()['result']
        assert res == {'error': 'task_execution_failed', 'code': 'E_IO'}, res
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_EXPOSE_FULL_PATHS': '1',
                 'MAI_ALLOWED_HOSTS': '127.0.0.1'}) as (client, env, _):
        tid = insert(env, 'organize_apply', legacy)
        check(client.get(f'/tasks/{tid}').json())


def test_s_e_upload_under_a_symlinked_ancestor_creates_nothing(tmp_path):
    """S-E: the upload directory is never created through the raw path: with a symlinked
    ancestor and the final directory absent, the upload is refused and nothing appears in the
    link target."""
    run = _run_dir(tmp_path)
    real = tmp_path / 'real'
    real.mkdir(mode=0o755)
    (tmp_path / 'link').symlink_to(real)
    target = tmp_path / 'link' / 'uploads'
    extra = {'MAI_UPLOAD_DIR': str(target), 'MAI_ALLOWED_SOURCE_ROOTS': str(target)}
    with _api(run, BIN, extra) as (client, _, _l):
        r = _upload(client, 'Desviado')
        assert r.status_code >= 400, r.text
        assert str(real) not in r.text and 'link' not in r.text
    assert list(real.iterdir()) == [], 'a directory was created in the link target'
    assert _rows(run) == []


@needs_fp
def test_s_g_cancel_during_staging_creation_keeps_the_slot(tmp_path):
    """S-G: the slot travels into the FIRST blocking job (staging creation). 4 requests are
    cancelled by the route deadline while that job still runs (test hook: it keeps its `.part`
    for 2.5 s); a 5th request must not get a slot before they end, so at most 4 partials (= 4
    slots) ever coexist. Nothing is left behind and nothing is imported."""
    import socket as _s
    run = _run_dir(tmp_path)
    fp = {'MAI_TEST_FAILPOINT': 'upload_staging_create', 'MAI_TEST_FAILPOINT_ACTION': 'sleep:2500',
          'MAI_TEST_UPLOAD_TIMEOUT_MS': '1000'}
    uploads = run / 'uploads'
    with _api(run, FP_BIN, fp) as (client, _, _l):
        boundary = 'mai-slot'
        head = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="c.epub"\r\n'
                'Content-Type: application/epub+zip\r\n\r\n').encode()

        def start():
            s = _s.create_connection((client.base_url.host, client.base_url.port))
            s.sendall((f'POST /import/upload HTTP/1.1\r\nHost: {client.base_url.host}:{client.base_url.port}\r\n'
                       f'Authorization: Bearer {TOKEN}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\n'
                       f'Content-Length: 100000\r\n\r\n').encode() + head + b'PK' * 100)
            return s

        socks = [start() for _ in range(4)]
        assert _wait(lambda: len(_parts(uploads)) == 4, 3)
        time.sleep(1.2)  # past the 1 s deadline: the 4 requests are cancelled, their jobs still run
        socks.append(start())
        peak, deadline = 0, time.monotonic() + 3.5
        while time.monotonic() < deadline:
            peak = max(peak, len(_parts(uploads)))
            time.sleep(0.02)
        for s in socks:
            s.close()
        assert peak <= 4, f'{peak} partials coexisted: a cancelled request freed its slot early'
        assert _wait(lambda: _parts(uploads) == [], 5)
        assert client.get('/health').status_code == 200
    assert _rows(run) == []


def test_s_g_parts_after_the_file_are_rejected_without_importing(server):
    """S-G: the multipart limits apply to the whole envelope, also AFTER the file; a second file
    is refused; nothing is imported."""
    with server() as (client, env, _):
        after = [('file', ('a.epub', epub_with('Depois')))] + [(f'junk{i}', (None, b'x')) for i in range(8)]
        r = client.post('/import/upload', files=after)
        assert r.status_code == 413, r.text
        two = [('file', ('a.epub', epub_with('Um'))), ('file', ('b.epub', epub_with('Dois')))]
        r = client.post('/import/upload', files=two)
        assert r.status_code == 413, r.text
        long_after = [('file', ('a.epub', epub_with('Cab'))), ('n' * 100, (None, b'x'))]
        r = client.post('/import/upload', files=long_after)
        assert r.status_code == 413, r.text
        assert os.listdir(env['MAI_UPLOAD_DIR']) == []
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT COUNT(*) FROM file').fetchone()[0] == 0
            editions = db.execute('SELECT COUNT(*) FROM edition').fetchone()[0]
        csv = b'Title,Author,My Rating\nLivro Extra,Autor Extra,5\n'
        r = client.post('/social/goodreads/import?create_missing=true',
                        files=[('file', ('l.csv', csv))] + [(f'j{i}', (None, b'x')) for i in range(8)])
        assert r.status_code == 413, r.text
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT COUNT(*) FROM edition').fetchone()[0] == editions
        # still usable afterwards
        assert client.post('/import/upload', files={'file': ('ok.epub', epub_with('Normal'))}).status_code == 201


def test_boot_cleanup_with_a_shared_staging_dir_spares_live_uploads(tmp_path):
    """Two APIs with DIFFERENT databases and the SAME upload dir: a proven orphan is cleaned; the
    active partial of the other live instance is never removed, in either boot order."""
    shared = tmp_path / 'shared'
    shared.mkdir(mode=0o700)
    extra = {'MAI_UPLOAD_DIR': str(shared), 'MAI_ALLOWED_SOURCE_ROOTS': str(shared)}
    (tmp_path / 'a').mkdir()
    (tmp_path / 'b').mkdir()
    run_a, run_b = _run_dir(tmp_path / 'a'), _run_dir(tmp_path / 'b')
    orphan = shared / '.mai-upload-0000000000000000000000000000000f.part'
    orphan.write_bytes(b'left by a kill')

    cm_a = _api(run_a, BIN, extra)
    client_a, _, _ = cm_a.__enter__()
    try:
        assert not orphan.exists(), 'proven orphan cleaned by the first boot'
        sock_a = _slow_upload(client_a, 'AtivoA')
        assert _wait(lambda: len(_parts(shared)) == 1)
        active_a = _parts(shared)
        with _api(run_b, BIN, extra) as (client_b, _, log_b):
            assert _parts(shared) == active_a, "B's boot removed A's live partial"
            log_b.seek(0)
            assert 'orphan_upload_parts_cleanup_skipped_shared_staging' in log_b.read()
            sock_a.close()
            assert _wait(lambda: _parts(shared) == [])
            # reverse order: B is uploading while A restarts
            sock_b = _slow_upload(client_b, 'AtivoB')
            assert _wait(lambda: len(_parts(shared)) == 1)
            active_b = _parts(shared)
            cm_a.__exit__(None, None, None)
            cm_a = _api(run_a, BIN, extra)
            cm_a.__enter__()
            assert _parts(shared) == active_b, "A's restart removed B's live partial"
            sock_b.close()
            assert _wait(lambda: _parts(shared) == [])
    finally:
        cm_a.__exit__(None, None, None)


# ================================================== c11 -> c12 (Security review of c11) ====

def test_s_d_structured_windows_paths_are_reduced_in_task_list_and_detail(server):
    """S-D: a STRUCTURED path field (`import_scan.payload.paths`) with Windows separators is reduced
    to its basename under redaction (loopback without Bearer and behind a proxy)."""
    import json
    paths = ['C:\\Users\\u\\Livros Equipe\\a.epub', '\\\\srv\\share\\Pasta X\\b.epub',
             '/srv/Equipe A/c.epub', 'D:']

    def insert(env):
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            return db.execute("INSERT INTO task(kind, status, payload_json, result_json, attempts) "
                              "VALUES ('import_scan', 'done', ?, '{}', 0)",
                              (json.dumps({'paths': paths}),)).lastrowid

    def check(task):
        text = json.dumps(task, ensure_ascii=False)
        for part in ('Users', 'Livros', 'srv', 'share', 'Pasta', 'Equipe', 'C:', 'D:'):
            assert part not in text, (part, task)
        assert task['payload'] == {'paths': ['a.epub', 'b.epub', 'c.epub', '<redacted>']}, task

    with server({'MAI_REQUIRE_AUTH_LOOPBACK': '0'}) as (client, env, _):
        bare = httpx.Client(base_url=client.base_url, timeout=10, trust_env=False)
        tid = insert(env)
        check(bare.get(f'/tasks/{tid}').json())
        check(next(t for t in bare.get('/tasks').json()['items'] if t['id'] == tid))
    with server({'MAI_BEHIND_TLS_PROXY': '1', 'MAI_EXPOSE_FULL_PATHS': '1',
                 'MAI_ALLOWED_HOSTS': '127.0.0.1'}) as (client, env, _):
        tid = insert(env)
        check(client.get(f'/tasks/{tid}').json())
        check(next(t for t in client.get('/tasks').json()['items'] if t['id'] == tid))


def _multipart(parts, boundary='mai-cap-boundary'):
    body = b''
    for headers, data in parts:
        body += f'--{boundary}\r\n{headers}\r\n\r\n'.encode() + data + b'\r\n'
    body += f'--{boundary}--\r\n'.encode()
    return {'Content-Type': f'multipart/form-data; boundary={boundary}'}, body


def test_s_g_oversized_header_block_is_rejected_while_reading(server):
    """S-G: each part's HEADER BLOCK has its own byte ceiling enforced while the body is read
    (an extension header the field checks never look at), before or after the file, in upload
    and CSV: 413, nothing published, no partial left, nothing imported."""
    pad = 'X-Pad: ' + 'a' * 4000
    epub = epub_with('Cabecalho')
    file_h = 'Content-Disposition: form-data; name="file"; filename="c.epub"\r\nContent-Type: application/epub+zip'
    junk_h = 'Content-Disposition: form-data; name="nota"'
    csv = b'Title,Author,My Rating\nLivro Pad,Autor Pad,5\n'
    csv_h = 'Content-Disposition: form-data; name="file"; filename="l.csv"\r\nContent-Type: text/csv'
    with server() as (client, env, _):
        def counts():
            with sqlite3.connect(env['MAI_DB_PATH']) as db:
                return (db.execute('SELECT COUNT(*) FROM file').fetchone()[0],
                        db.execute('SELECT COUNT(*) FROM edition').fetchone()[0])
        base = counts()
        cases = {
            'before': [(junk_h + '\r\n' + pad, b'x'), (file_h, epub)],
            'in-file-part': [(file_h + '\r\n' + pad, epub)],
            'after': [(file_h, epub), (junk_h + '\r\n' + pad, b'x')],
        }
        for name, parts in cases.items():
            headers, body = _multipart(parts)
            r = client.post('/import/upload', headers=headers, content=body)
            assert r.status_code == 413, (name, r.status_code, r.text)
            assert os.listdir(env['MAI_UPLOAD_DIR']) == [], (name, os.listdir(env['MAI_UPLOAD_DIR']))
        for name, parts in {'before': [(junk_h + '\r\n' + pad, b'x'), (csv_h, csv)],
                            'after': [(csv_h, csv), (junk_h + '\r\n' + pad, b'x')]}.items():
            headers, body = _multipart(parts)
            r = client.post('/social/goodreads/import?create_missing=true', headers=headers, content=body)
            assert r.status_code == 413, (name, r.status_code, r.text)
        assert counts() == base, 'something was imported'
        # a normal envelope with ordinary headers still works
        headers, body = _multipart([(file_h, epub)])
        assert client.post('/import/upload', headers=headers, content=body).status_code == 201


@needs_fp
def test_uploads_fail_closed_without_the_staging_guard(tmp_path):
    """Boot: if the staging directory cannot be opened/locked at boot (test failpoint), uploads of
    that instance are refused (503, controlled code, no path) and NO partial is ever created; a
    second instance sharing the directory boots, cleans a proven orphan and has nothing of the
    first one to remove."""
    shared = tmp_path / 'shared'
    shared.mkdir(mode=0o700)
    extra = {'MAI_UPLOAD_DIR': str(shared), 'MAI_ALLOWED_SOURCE_ROOTS': str(shared)}
    (tmp_path / 'a').mkdir()
    (tmp_path / 'b').mkdir()
    run_a, run_b = _run_dir(tmp_path / 'a'), _run_dir(tmp_path / 'b')
    with _api(run_a, FP_BIN, {**extra, 'MAI_TEST_FAILPOINT': 'staging_lock_open'}) as (client_a, _, log_a):
        log_a.seek(0)
        assert 'uploads_disabled_staging_unavailable' in log_a.read()
        r = _upload(client_a, 'SemGuarda')
        assert r.status_code == 503 and 'E_STAGING_UNAVAILABLE' in r.text, r.text
        assert str(shared) not in r.text
        sock = _slow_upload(client_a, 'SemGuardaLento')
        time.sleep(0.6)
        assert os.listdir(shared) == [], 'a partial was created without the guard'
        sock.close()
        orphan = shared / '.mai-upload-000000000000000000000000000000ff.part'
        orphan.write_bytes(b'left by a kill')
        with _api(run_b, BIN, extra) as (client_b, _, _l):
            assert not orphan.exists(), 'B obtained the guard and cleaned the proven orphan'
            assert _upload(client_b, 'ComGuarda').status_code == 201
        assert _upload(client_a, 'AindaSemGuarda').status_code == 503
    assert _rows(run_a) == []
    assert len(_rows(run_b)) == 1


# ================================================== c12 -> c13 (Security review of c12) ====

def test_s_g_boundary_is_read_like_the_parser_and_never_passed_through(server):
    """S-G: the scanner and the parser read the SAME boundary (multer's rules, first Content-Type);
    a framing the scanner cannot inspect is refused, never passed through. Upload AND CSV:
    boundaries of 71/200/1000 bytes, quoted, extra and duplicated parameters, duplicated header,
    over-cap header with each of them, and a body delivered in 1-byte pieces across the CRLFCRLF
    terminator and the delimiter. Refusals publish nothing, import nothing, leave no partial;
    valid envelopes still succeed."""
    pad = 'X-Pad: ' + 'a' * 4000
    epub = epub_with('Delimitador')
    csv = b'Title,Author,My Rating\nLivro Delim,Autor Delim,5\n'
    file_h = 'Content-Disposition: form-data; name="file"; filename="d.epub"\r\nContent-Type: application/epub+zip'
    csv_h = 'Content-Disposition: form-data; name="file"; filename="l.csv"\r\nContent-Type: text/csv'
    note_h = 'Content-Disposition: form-data; name="nota"'
    b = 'mai-q-boundary'
    accepted = [f'multipart/form-data; boundary="{b}"',
                f'multipart/form-data; charset=utf-8; boundary={b}; x-extra=1']

    def one_byte(data):
        for i in range(len(data)):
            yield data[i:i + 1]

    with server() as (client, env, _):
        upload_dir = env['MAI_UPLOAD_DIR']

        def counts():
            with sqlite3.connect(env['MAI_DB_PATH']) as db:
                return (db.execute('SELECT COUNT(*) FROM file').fetchone()[0],
                        db.execute('SELECT COUNT(*) FROM edition').fetchone()[0])

        def refused(route, headers, body, status=None, label=''):
            r = client.post(route, headers=headers, content=body)
            assert 400 <= r.status_code < 500, (route, label, r.status_code, r.text)
            if status:
                assert r.status_code == status, (route, label, r.status_code, r.text)
            assert upload_dir not in r.text
            assert os.listdir(upload_dir) == [], (route, label, os.listdir(upload_dir))

        base = counts()
        for route, fh, data in (('/import/upload', file_h, epub),
                                ('/social/goodreads/import?create_missing=true', csv_h, csv)):
            for n in (71, 200, 1000):
                long_b = 'b' * n
                for parts in ([(fh, data)], [(fh + '\r\n' + pad, data)], [(fh, data), (note_h + '\r\n' + pad, b'x')]):
                    headers, body = _multipart(parts, boundary=long_b)
                    refused(route, headers, body, label=f'boundary {n}')
            for ct in accepted:
                _, body = _multipart([(fh + '\r\n' + pad, data)], boundary=b)
                refused(route, {'Content-Type': ct}, body, 413, ct)
                _, body = _multipart([(fh, data), (note_h + '\r\n' + pad, b'x')], boundary=b)
                refused(route, {'Content-Type': ct}, body, 413, ct + ' after')
            _, body = _multipart([(fh, data)], boundary=b)
            refused(route, {'Content-Type': f'multipart/form-data; boundary={b}; boundary=outro'}, body,
                    label='duplicated parameter')
            _, body_pad = _multipart([(fh + '\r\n' + pad, data)], boundary=b)
            refused(route, {'Content-Type': f'multipart/form-data; boundary={b}; Boundary="{b}"'}, body_pad,
                    label='duplicated parameter + over-cap')
            refused(route, [('Content-Type', f'multipart/form-data; boundary={b}'),
                            ('Content-Type', 'multipart/form-data; boundary=outro')], body,
                    label='duplicated header')
            refused(route, {'Content-Type': 'application/octet-stream'}, body, label='not multipart')
            # 1-byte pieces: the over-cap header block spans the CRLFCRLF and the delimiter
            _, frag = _multipart([(fh, data), (note_h + '\r\n' + pad, b'x')], boundary=b)
            refused(route, {'Content-Type': f'multipart/form-data; boundary={b}'}, one_byte(frag), 413,
                    '1-byte pieces')
        assert counts() == base, 'something was imported by a refused envelope'

        # valid envelopes keep working: quoted, extra parameter, 1-byte pieces, 70-byte boundary
        for ct in accepted:
            _, body = _multipart([(file_h, epub_with('Valido ' + ct[-8:]))], boundary=b)
            assert client.post('/import/upload', headers={'Content-Type': ct}, content=body).status_code == 201
        _, body = _multipart([(file_h, epub_with('Fragmentado'))], boundary=b)
        r = client.post('/import/upload', headers={'Content-Type': f'multipart/form-data; boundary={b}'},
                        content=one_byte(body))
        assert r.status_code == 201, r.text
        headers, body = _multipart([(file_h, epub_with('Setenta'))], boundary='c' * 70)
        assert client.post('/import/upload', headers=headers, content=body).status_code == 201
        _, body = _multipart([(csv_h, csv)], boundary=b)
        r = client.post('/social/goodreads/import?create_missing=true',
                        headers={'Content-Type': accepted[1]}, content=body)
        assert r.status_code == 200, r.text
        assert not [n for n in os.listdir(upload_dir) if n.startswith('.mai-upload-')]
