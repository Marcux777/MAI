"""Security (fix14 review, condition 5): an upload whose source cannot be pinned answers
`500 {"detail": "E_SOURCE_PIN_UNAVAILABLE"}` over HTTP, keeps nothing (no catalogue row, no
retained upload) and logs neither the token nor a path or the file name.

Two causes reach it: the alias cannot be built (`TMPDIR` missing: `with_pinned_source`) and the
helper cannot be handed the descriptor (C4: `mai_extract::ocr`, mapped through
`PortError::SourcePinUnavailable`)."""
import os
import sqlite3

import httpx
import pytest
from conftest import TOKEN
from slice4_support import (
    api_env,
    run_dir,
    spawn_on_fd,
    stop,
    tcp_listener,
    wait_event,
    xobject_pdf,
)

NAME = 'segredo-do-usuario.pdf'


@pytest.mark.parametrize('cause', ['no_tmpdir', 'helper_cannot_get_the_descriptor'])
def test_unpinnable_upload_is_500_with_the_code_only_and_keeps_nothing(tmp_path, cause):
    run = run_dir(tmp_path)
    if cause == 'no_tmpdir':
        env = api_env(run, TMPDIR=str(run / 'no-such-tmp'))
    else:
        fakebin = tmp_path / 'fakebin'
        fakebin.mkdir()
        helper = fakebin / 'pdftotext'
        helper.write_text('#!/nonexistent/interpreter\n')  # `execve` fails once the fd is requested
        helper.chmod(0o755)
        env = api_env(run, PATH=str(fakebin))  # no real helper further down PATH
    owner = tcp_listener()
    proc, log = spawn_on_fd(run, owner, env=env)
    try:
        port = wait_event(proc, log, 'api_listening')['port']
        with httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=30, trust_env=False,
                          headers={'Authorization': f'Bearer {TOKEN}'}) as client:
            response = client.post('/import/upload', files={'file': (NAME, xobject_pdf('no text'))})
            assert (response.status_code, response.json()) == (500, {'detail': 'E_SOURCE_PIN_UNAVAILABLE'})
            assert client.get('/books').json()['total'] == 0
    finally:
        stop(proc)
        owner.close()
    with sqlite3.connect(run / 'test.db') as db:
        assert db.execute('SELECT COUNT(*) FROM file').fetchone() == (0,)
        assert db.execute('SELECT COUNT(*) FROM edition').fetchone() == (0,)
    left = [p for p in (run / 'uploads').rglob('*') if p.is_file()]
    assert left == [], left
    text = log.read_text()
    assert TOKEN not in text and str(tmp_path) not in text and NAME not in text
    assert 'segredo' not in os.listdir(run)
