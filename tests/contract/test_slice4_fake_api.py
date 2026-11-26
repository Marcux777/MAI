"""Slice 4 (REQ16), N16.6: the `mai-fake-api` test double (crate `mai-testkit`, `publish = false`,
outside the production builds). It adopts `--listen-fd <n>` like the real child and behaves as
`MAI_FAKE_MODE` says, deterministically. The Qt `ManagedBackend` tests (MB5/MB7/MB8) rely on it."""
import json
import os
import subprocess
import threading
import time
import tomllib

import httpx
import pytest
from conftest import ROOT
from slice4_support import (
    FAKE_BIN,
    assert_port_taken,
    events,
    require_binary,
    run_dir,
    spawn_on_fd,
    stop,
    tcp_listener,
    wait_event,
)

FLOOD = 10 * 1024 * 1024


def _fake(run, owner, mode, **extra):
    env = {'PATH': os.environ.get('PATH', '/usr/bin:/bin')}
    if mode is not None:
        env['MAI_FAKE_MODE'] = mode
    env.update(extra)
    return spawn_on_fd(run, owner, env=env, binary=FAKE_BIN, log_name=f'fake-{mode}.log')


def test_fake_api_is_an_elf_outside_production_packages():
    assert require_binary(FAKE_BIN).read_bytes()[:4] == b'\x7fELF'
    manifest = tomllib.loads((ROOT / 'rust/crates/mai-testkit/Cargo.toml').read_text())
    assert manifest['package']['publish'] is False
    # no production crate depends on it
    for crate in ('mai-cli', 'mai-api', 'mai-runtime', 'mai-extract', 'mai-db', 'mai-core', 'mai-providers'):
        assert 'mai-testkit' not in (ROOT / f'rust/crates/{crate}/Cargo.toml').read_text(), crate


def test_fake_api_ok_announces_the_inherited_port_and_serves_health(tmp_path):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    port = owner.getsockname()[1]
    proc, log = _fake(run, owner, 'ok')
    try:
        assert wait_event(proc, log, 'api_listening') == {'level': 'INFO', 'event': 'api_listening', 'port': port}
        with httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=5, trust_env=False) as c:
            assert c.get('/health').json() == {'status': 'ok', 'db': 'ok'}
            assert c.get('/books').status_code == 404
        assert proc.poll() is None
    finally:
        stop(proc)
        owner.close()


def test_fake_api_announce_then_exit(tmp_path):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    port = owner.getsockname()[1]
    proc, log = _fake(run, owner, 'announce_then_exit')
    try:
        assert wait_event(proc, log, 'api_listening')['port'] == port
        started = time.monotonic()
        code = proc.wait(timeout=5)
        assert code == 1 and time.monotonic() - started < 2, code
        # the parent still holds the socket: no substitute can bind the port
        assert_port_taken(port)
    finally:
        stop(proc)
        owner.close()


def test_fake_api_never_announce(tmp_path):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    proc, log = _fake(run, owner, 'never_announce')
    try:
        time.sleep(1.0)
        assert proc.poll() is None
        assert 'api_listening' not in [e.get('event') for e in events(log)]
    finally:
        stop(proc)
        owner.close()


def test_fake_api_wrong_port(tmp_path):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    port = owner.getsockname()[1]
    proc, log = _fake(run, owner, 'wrong_port')
    try:
        announced = wait_event(proc, log, 'api_listening')['port']
        assert isinstance(announced, int) and announced != port and 0 < announced < 65536
    finally:
        stop(proc)
        owner.close()


@pytest.mark.parametrize('mode,expected', [('exit_code:7', 7), ('exit_code:0', 0), ('exit_code:x', 2),
                                           ('unknown', 2), (None, 2)])
def test_fake_api_exit_codes_and_invalid_modes(tmp_path, mode, expected):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    proc, log = _fake(run, owner, mode)
    try:
        assert proc.wait(timeout=5) == expected
        assert 'api_listening' not in [e.get('event') for e in events(log)]
    finally:
        stop(proc)
        owner.close()


def test_fake_api_requires_listen_fd(tmp_path):
    run = run_dir(tmp_path)
    proc = subprocess.Popen([str(require_binary(FAKE_BIN))], env={'MAI_FAKE_MODE': 'ok'}, cwd=run,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    assert proc.wait(timeout=5) == 2


def test_fake_api_stderr_flood_before_announcing(tmp_path):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    port = owner.getsockname()[1]
    fd = owner.fileno()
    proc = subprocess.Popen([str(require_binary(FAKE_BIN)), '--listen-fd', str(fd)],
                            env={'MAI_FAKE_MODE': 'stderr_flood'}, cwd=run, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, pass_fds=(fd,))
    seen = {'flood': 0}
    announced = threading.Event()

    def drain():
        for line in proc.stderr:
            if b'"api_listening"' in line:
                seen['port'] = json.loads(line)['port']
                announced.set()
                return
            seen['flood'] += len(line)

    reader = threading.Thread(target=drain, daemon=True)
    reader.start()
    try:
        assert announced.wait(20), seen
        assert seen == {'flood': FLOOD, 'port': port}
        with httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=5, trust_env=False) as c:
            assert c.get('/health').status_code == 200
    finally:
        stop(proc)
        owner.close()


def test_fake_api_record_logs_every_request_with_headers(tmp_path):
    run = run_dir(tmp_path)
    record = tmp_path / 'record.jsonl'
    owner = tcp_listener()
    port = owner.getsockname()[1]
    proc, log = _fake(run, owner, 'record', MAI_FAKE_RECORD=str(record))
    try:
        wait_event(proc, log, 'api_listening')
        with httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=5, trust_env=False) as c:
            assert c.get('/health').status_code == 200
            assert c.get('/books', headers={'Authorization': 'Bearer sentinel-1'}).status_code == 404
            assert c.post('/import/upload', content=b'x' * 10,
                          headers={'Authorization': 'Bearer sentinel-2'}).status_code == 404
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and (not record.exists() or len(record.read_text().splitlines()) < 3):
            time.sleep(0.05)
        rows = [json.loads(line) for line in record.read_text().splitlines()]
        assert [(r['method'], r['path']) for r in rows] == [('GET', '/health'), ('GET', '/books'),
                                                           ('POST', '/import/upload')]
        bearers = [v for r in rows for k, v in r['headers'] if k == 'authorization']
        assert bearers == ['Bearer sentinel-1', 'Bearer sentinel-2']
        assert all(['host', f'127.0.0.1:{port}'] in r['headers'] for r in rows)
    finally:
        stop(proc)
        owner.close()
