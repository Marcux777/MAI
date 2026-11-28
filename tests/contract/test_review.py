"""Contract tests for the review queue (O4/O5) and cross-process organizer exclusion (O3)."""
import io
import json
import sqlite3
import subprocess
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from conftest import BIN


def epub_with(title, author='Autor'):
    data = io.BytesIO()
    with zipfile.ZipFile(data, 'w') as archive:
        archive.writestr(zipfile.ZipInfo('META-INF/container.xml', date_time=(2020, 1, 1, 0, 0, 0)), '<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>')
        archive.writestr(zipfile.ZipInfo('book.opf', date_time=(2020, 1, 1, 0, 0, 0)), f'<package xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator></metadata></package>')
    return data.getvalue()


def run_cli(name, args, env):
    return subprocess.run([str(BIN.with_name(name)), *args], env=env, cwd=Path(env['MAI_DB_PATH']).parent,
                          check=False, capture_output=True, timeout=20)


def start_provider_mock(doc):
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            data = json.dumps({'docs': [doc]}).encode()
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
    return mock, thread


def test_ingest_to_review_pending_to_resolve_uses_flat_candidates(server):
    """O4: the ingestion itself writes the Python flat format that review/resolve consume."""
    # Same author, clearly different title => score in the review band [0.65, 0.85).
    mock, thread = start_provider_mock({'key': '/works/OL9W', 'title': 'Totally Different Remote Title',
                                        'author_name': ['Autor'], 'first_publish_year': 2021})
    try:
        with server({'MAI_OPENLIBRARY_BASE_URL': f'http://127.0.0.1:{mock.server_port}'}) as (client, env, _):
            response = client.post('/import/upload', files={'file': ('book.epub', epub_with('Contrato Local'))})
            assert response.status_code == 201, response.text
            eid = response.json()['edition_id']
            with sqlite3.connect(env['MAI_DB_PATH']) as db:
                raw = db.execute('SELECT candidates_json, auto_accepted FROM identify_result WHERE edition_id=?', (eid,)).fetchone()
            assert raw is not None, 'ingestion must record identify_result'
            stored = json.loads(raw[0])
            assert stored and 'provider' in stored[0] and 'candidate' not in stored[0], stored
            pending = client.get('/review-pending', params={'min_score': 0.0}).json()
            item = next(i for i in pending['items'] if i['edition_id'] == eid)
            assert item['candidates'][0]['provider'] == 'openlibrary'
            assert item['candidates'][0]['title'] == 'Totally Different Remote Title'
            assert item['candidates'][0]['authors'] == ['Autor']
            response = client.post('/review/resolve', json={'edition_id': eid, 'candidate_index': 0})
            assert response.status_code == 200, response.text
            assert response.json()['provider'] == 'openlibrary'
            assert client.get(f'/books/{eid}').json()['edition']['title'] == 'Totally Different Remote Title'
    finally:
        mock.shutdown()
        mock.server_close()
        thread.join(timeout=3)


def test_legacy_nested_candidates_json_still_readable(server):
    """O4 (compat): databases written by earlier Rust builds keep the nested layout."""
    with server() as (client, env, _):
        eid = client.post('/import/upload', files={'file': ('book.epub', epub_with('Legado'))}).json()['edition_id']
        nested = json.dumps([{'stage': 'search', 'candidate': {'source': 'openlibrary', 'title': 'Título Antigo', 'authors': ['Fulano'],
                                                                'ids': {}, 'year': 2001, 'categories': []}, 'score': 0.7,
                              'title_sim': 0.5, 'author_sim': 0.5}])
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            db.execute('INSERT OR REPLACE INTO identify_result(edition_id, auto_accepted, top_score, candidates_json) VALUES (?, 0, .7, ?)', (eid, nested))
        item = client.get('/review-pending').json()['items'][0]
        assert item['candidates'][0]['provider'] == 'openlibrary'
        assert item['candidates'][0]['title'] == 'Título Antigo'
        response = client.post('/review/resolve', json={'edition_id': eid, 'candidate_index': 0})
        assert response.json()['provider'] == 'openlibrary'
        assert client.get(f'/books/{eid}').json()['edition']['title'] == 'Título Antigo'


def test_review_pending_max_score_rule(server):
    """O5 (REQ2): default max 0.85 with '<'; an explicit max_score is inclusive ('<=')."""
    with server() as (client, env, _):
        ids = [client.post('/import/upload', files={'file': ('b.epub', epub_with(t))}).json()['edition_id']
               for t in ('A845', 'A850', 'A840')]
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            for eid, score in zip(ids, (0.845, 0.85, 0.84)):
                db.execute('INSERT OR REPLACE INTO identify_result(edition_id, auto_accepted, top_score, candidates_json) VALUES (?, 0, ?, ?)', (eid, score, '[]'))

        def total(**params):
            return sorted(i['edition_id'] for i in client.get('/review-pending', params=params).json()['items'])

        assert total() == sorted([ids[0], ids[2]]), 'default: 0.845 and 0.84 enter, 0.85 does not'
        assert total(max_score=0.85) == sorted(ids), 'explicit max_score is inclusive'
        assert total(max_score=0.845) == sorted([ids[0], ids[2]])
        assert total(max_score=0.84) == [ids[2]]
        assert total(max_score=0.844) == [ids[2]]


def test_mai_organize_refuses_live_api_owner_and_reconciles_applying(server):
    """O3: apply/rollback need exclusive ownership of the DB lock and reconcile first."""
    with server() as (client, env, _):
        assert client.post('/import/upload', files={'file': ('book.epub', epub_with('Dois Processos'))}).status_code == 201
        mid = client.post('/organize/preview', json={'root': env['MAI_LIBRARY_DIR'], 'template': '{author}/{title}.{ext}'}).json()['manifest_id']
        for args in (['apply', str(mid)], ['rollback', str(mid)]):
            result = run_cli('mai-organize', args, env)
            assert result.returncode != 0, 'must refuse while mai-api owns the lock'
            assert b'db_locked' in result.stderr
        assert client.get(f'/organize/{mid}').json()['status'] == 'preview'
    # API gone: simulate a crash that left the op in flight, then the CLI must reconcile and resume.
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        db.execute("UPDATE organize_manifest SET status='applying', watcher_state='stopped' WHERE id=?", (mid,))
        db.execute("UPDATE organize_op SET status='moving' WHERE manifest_id=? AND status='planned'", (mid,))
    result = run_cli('mai-organize', ['apply', str(mid)], env)
    assert result.returncode == 0, result.stderr
    with sqlite3.connect(env['MAI_DB_PATH']) as db:
        assert db.execute('SELECT status FROM organize_manifest WHERE id=?', (mid,)).fetchone() == ('applied',)
        assert db.execute("SELECT COUNT(*) FROM organize_op WHERE manifest_id=? AND status NOT IN ('done','skipped')", (mid,)).fetchone() == (0,)


def _lock_is_held(env, pid):
    """A0 (§A0 item 2): the catalog lock is a `flock(LOCK_EX)` on the inode of the database, held
    by process `pid`. Read-only view of `/proc/locks` (never takes a lock): no line on the inode is
    `False`; exactly one `FLOCK ADVISORY WRITE` line of `pid` is `True`; anything else is an error."""
    try:
        lines = Path('/proc/locks').read_text().splitlines()
    except OSError as err:
        raise RuntimeError(f'/proc/locks unreadable: {err}') from err
    ino = Path(env['MAI_DB_PATH']).stat().st_ino
    found = []
    for line in lines:
        fields = line.split()
        if '->' in fields or len(fields) < 6 or fields[1] != 'FLOCK':
            continue
        parts = fields[5].split(':')
        if len(parts) == 3 and int(parts[2], 10) == ino:
            found.append(fields)
    if not found:
        return False
    if len(found) != 1:
        raise RuntimeError(f'more than one FLOCK on the database inode: {found}')
    kind, owner = found[0][2:4], found[0][4]
    if kind != ['ADVISORY', 'WRITE']:
        raise RuntimeError(f'catalog lock is not an exclusive flock: {found[0]}')
    if not owner.isdigit() or int(owner) <= 0:
        raise RuntimeError(f'catalog lock without a valid pid: {found[0]}')
    if int(owner) != pid:
        raise RuntimeError(f'catalog lock held by pid {owner}, not {pid}')
    return True


def test_mai_import_refuses_live_api_owner_then_runs_alone(server):
    """N3: mai-import (scan) excludes/is excluded by the DB lock owner like mai-organize."""
    with server() as (_client, env, _):
        result = run_cli('mai-import', [env['MAI_UPLOAD_DIR']], env)
        assert result.returncode != 0
        assert b'db_locked' in result.stderr
    # API gone: the same command now runs.
    result = run_cli('mai-import', [env['MAI_UPLOAD_DIR']], env)
    assert result.returncode == 0, result.stderr


def test_mai_import_watch_owner_excludes_mai_organize_apply_and_vice_versa(server):
    """N3: two real CLI processes: a live `mai-import --watch` owns the lock."""
    import time
    with server() as (client, env, _):
        client.post('/import/upload', files={'file': ('book.epub', epub_with('Exclusao'))})
        mid = client.post('/organize/preview', json={'root': env['MAI_LIBRARY_DIR'], 'template': '{author}/{title}.{ext}'}).json()['manifest_id']
    proc = subprocess.Popen([str(BIN.with_name('mai-import')), '--watch', env['MAI_UPLOAD_DIR']], env=env,
                            cwd=Path(env['MAI_DB_PATH']).parent, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            if _lock_is_held(env, proc.pid) or proc.poll() is not None:
                break
            time.sleep(0.05)
        assert proc.poll() is None and _lock_is_held(env, proc.pid), 'mai-import --watch must own the lock'
        assert not (Path(env['MAI_DB_PATH']).parent / '.mai-worker.lock').exists()
        for args in (['apply', str(mid)], ['rollback', str(mid)]):
            result = run_cli('mai-organize', args, env)
            assert result.returncode != 0 and b'db_locked' in result.stderr
        second = run_cli('mai-import', [env['MAI_UPLOAD_DIR']], env)
        assert second.returncode != 0 and b'db_locked' in second.stderr
        with sqlite3.connect(env['MAI_DB_PATH']) as db:
            assert db.execute('SELECT status FROM organize_manifest WHERE id=?', (mid,)).fetchone() == ('preview',)
    finally:
        proc.terminate()
        proc.wait(timeout=5)
    result = run_cli('mai-organize', ['apply', str(mid)], env)
    assert result.returncode == 0, result.stderr


def test_mai_api_second_instance_emits_worker_lock_held(server):
    """Two real mai-api processes on one DB: the second one is refused by the catalog lock of the
    A0 (`db_locked`)."""
    with server() as (_client, env, run):
        log = run / 'second.log'
        with log.open('w') as out:
            proc = subprocess.run([str(BIN), '--host', '127.0.0.1', '--port', '0'], env=env, cwd=run,
                                  stdout=out, stderr=out, timeout=20, check=False)
        assert proc.returncode != 0
        assert 'db_locked' in log.read_text()
