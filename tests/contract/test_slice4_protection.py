"""Slice 4 (REQ16), N16.4 and N16.5, against the real `mai-api` binary.

- N16.4: the process makes itself non-dumpable (`/proc/<pid>/environ` unreadable to other
  processes of the same UID) with `RLIMIT_CORE` 0/0; with `MAI_MANAGED_PARENT_PID` it arms
  `PR_SET_PDEATHSIG(SIGKILL)` and refuses to start (`parent_gone`) under any other parent.
- N16.5: the helpers (`pdftotext`, ...) read the pinned source through `/proc/self/fd/<n>` with
  the descriptor inherited under the same number, get a CLOSED environment (no `MAI_*`) and no
  other descriptor of the API (database, locks, the adopted listening socket)."""
import os
import shutil
import signal
import subprocess
import sys
import textwrap
import threading
import time

import httpx
import pytest
from conftest import BIN, TOKEN, create_db
from slice4_support import (
    FAILPOINTS_BIN,
    HELPER_ENV_ALLOWLIST,
    ISBN,
    SHELL_OWN_VARS,
    api_env,
    event_names,
    provider_recorder,
    require_binary,
    run_dir,
    spawn,
    spawn_on_fd,
    stop,
    tcp_listener,
    wait_event,
    xobject_pdf,
)

SENTINEL = 'sentinel-google-key-7f3a'


def _read(path: str) -> bytes:
    with open(path, 'rb') as fh:
        return fh.read()


def _core_limit(pid: int) -> list[str]:
    for line in _read(f'/proc/{pid}/limits').decode().splitlines():
        if line.startswith('Max core file size'):
            return line.split()[4:6]
    raise AssertionError('no core limit line')


def _alive(pid: int) -> bool:
    try:
        state = _read(f'/proc/{pid}/stat').decode().rsplit(')', 1)[1].split()[0]
    except FileNotFoundError:
        return False
    return state not in ('Z', 'X')


@pytest.mark.parametrize('mode', ['managed_listen_fd', 'plain_port'])
def test_api_process_is_not_dumpable_and_has_no_core_limit(tmp_path, mode):
    run = run_dir(tmp_path)
    # negative control: a normal child of ours has a readable environ
    control = subprocess.Popen(['sleep', '30'], env={'CONTROL': '1'})
    try:
        deadline = time.monotonic() + 5
        while b'CONTROL=1' not in _read(f'/proc/{control.pid}/environ'):
            assert time.monotonic() < deadline, 'controle: environ do filho comum não ficou legível'
            time.sleep(0.02)
    finally:
        control.kill()
        control.wait()
    owner = tcp_listener()
    try:
        if mode == 'managed_listen_fd':
            env = api_env(run, MAI_MANAGED_PARENT_PID=str(os.getpid()))
            proc, log = spawn_on_fd(run, owner, env=env)
        else:
            proc, log = spawn(run, ['--host', '127.0.0.1', '--port', '0'])
        try:
            wait_event(proc, log, 'api_listening')
            with pytest.raises(PermissionError):
                _read(f'/proc/{proc.pid}/environ')
            assert _core_limit(proc.pid) == ['0', '0']
        finally:
            stop(proc)
    finally:
        owner.close()


PARENT = textwrap.dedent('''
    import os, socket, subprocess, sys, time
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    sock.listen(16)
    env = dict(os.environ, MAI_MANAGED_PARENT_PID=str(os.getpid()))
    with open(sys.argv[2], "wb") as log:
        child = subprocess.Popen([sys.argv[1], "--listen-fd", str(sock.fileno())], env=env,
                                 cwd=sys.argv[3], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                 stderr=log, close_fds=True, pass_fds=(sock.fileno(),))
    print(child.pid, flush=True)
    time.sleep(600)
''')


def test_managed_child_dies_with_its_parent(tmp_path):
    """MB7/N16.4: the managing parent is SIGKILLed => the child disappears within 2 s."""
    run = run_dir(tmp_path)
    log = run / 'api.log'
    create_db(api_env(run), run)
    parent = subprocess.Popen([sys.executable, '-I', '-c', PARENT, str(require_binary(BIN)), str(log), str(run)],
                              env=api_env(run), stdout=subprocess.PIPE, text=True)
    child = None
    try:
        child = int(parent.stdout.readline())
        deadline = time.monotonic() + 15
        while 'api_listening' not in event_names(log):
            assert time.monotonic() < deadline and _alive(child), event_names(log)
            time.sleep(0.05)
        parent.kill()
        parent.wait(timeout=5)
        deadline = time.monotonic() + 2
        while _alive(child) and time.monotonic() < deadline:
            time.sleep(0.02)
        assert not _alive(child), 'filho órfão sobreviveu à morte do pai'
    finally:
        if parent.poll() is None:
            parent.kill()
            parent.wait()
        if child is not None and _alive(child):
            os.kill(child, signal.SIGKILL)


@pytest.mark.parametrize('declared', ['1', '0', 'not-a-pid', ''])
def test_managed_child_refuses_a_parent_other_than_the_declared_one(tmp_path, declared):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    try:
        proc, log = spawn_on_fd(run, owner, env=api_env(run, MAI_MANAGED_PARENT_PID=declared), create_db=False)
        try:
            code = proc.wait(timeout=15)
        finally:
            stop(proc)
        names = event_names(log)
        assert code != 0 and 'parent_gone' in names, (code, names)
        assert 'api_listening' not in names and not (run / 'test.db').exists(), names
    finally:
        owner.close()


FAKE_PDFTOTEXT = '''#!/bin/sh
out='{out}'
env > "$out/env.txt"
ls -l /proc/$$/fd > "$out/fds.txt"
readlink "$5" > "$out/alias.txt"
cat "$5" > "$out/read.bin"
printf 'ISBN {isbn}\\n'
'''


def _upload(port: int, content: bytes):
    with httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=30, trust_env=False,
                      headers={'Authorization': f'Bearer {TOKEN}'}) as client:
        return client.post('/import/upload', files={'file': ('scan.pdf', content)})


def test_helpers_get_pinned_fd_and_a_clean_environment(tmp_path):
    """N16.5 with a fake `pdftotext` that dumps what it received."""
    run = run_dir(tmp_path)
    fakebin, out = tmp_path / 'fakebin', tmp_path / 'helper-out'
    fakebin.mkdir()
    out.mkdir()
    script = fakebin / 'pdftotext'
    script.write_text(FAKE_PDFTOTEXT.format(out=out, isbn=ISBN))
    script.chmod(0o755)
    owner = tcp_listener()
    content = xobject_pdf('no text for lopdf')
    with provider_recorder() as (provider_url, queries):
        env = api_env(run, MAI_MANAGED_PARENT_PID=str(os.getpid()), MAI_GOOGLE_BOOKS_KEY=SENTINEL,
                      PATH=f'{fakebin}:{os.environ.get("PATH", "/usr/bin:/bin")}', LANG='C.UTF-8',
                      HOME=str(tmp_path), MAI_OPENLIBRARY_BASE_URL=provider_url, MAI_PROVIDER_TIMEOUT='2')
        proc, log = spawn_on_fd(run, owner, env=env)
        try:
            port = wait_event(proc, log, 'api_listening')['port']
            response = _upload(port, content)
            assert response.status_code == 201, response.text
        finally:
            stop(proc)
            owner.close()
    # the helper ran and read EXACTLY the pinned bytes through its own /proc/self/fd/<n>
    assert (out / 'read.bin').read_bytes() == content
    alias = (out / 'alias.txt').read_text().strip()
    assert alias.startswith('/proc/self/fd/'), alias
    n = alias.rsplit('/', 1)[1]
    fds = {}
    for line in (out / 'fds.txt').read_text().splitlines():
        if ' -> ' in line:
            left, target = line.split(' -> ', 1)
            fds[left.split()[-1]] = target
    assert int(n) >= 3 and fds.get(n, '').endswith('.pdf'), (n, fds)
    # C4: the helper holds ONLY 0, 1, 2 and the pinned file (the shell's own handle on the script
    # it runs is not inherited from mai-api): never the listener, the database or a lock
    own = {k for k, t in fds.items() if t == str(script)}
    assert set(fds) - own == {'0', '1', '2', n}, fds
    assert fds['0'] == '/dev/null', fds
    # closed environment: allow-list only, no MAI_*, no secret
    text = (out / 'env.txt').read_text()
    names = {line.split('=', 1)[0] for line in text.splitlines() if '=' in line}
    assert not [k for k in names if k.startswith('MAI_')], names
    assert TOKEN not in text and SENTINEL not in text
    assert names <= HELPER_ENV_ALLOWLIST | SHELL_OWN_VARS, names - HELPER_ENV_ALLOWLIST - SHELL_OWN_VARS
    assert {'PATH', 'LANG'} <= names, names
    # the helper output was used: the provider was queried with the ISBN it printed
    assert any(ISBN in q for q in queries), queries


SLOW_PDFTOTEXT = """#!/bin/sh
echo $$ > '{out}/helper.pid'
exec sleep 30
"""


def _quiet_upload(port: int, content: bytes) -> None:
    try:
        _upload(port, content)
    except httpx.HTTPError:
        pass  # the server is killed mid-request on purpose


def test_helper_dies_when_the_api_is_killed(tmp_path):
    """C5: a helper running when `mai-api` is SIGKILLed does not survive it (PDEATHSIG)."""
    run = run_dir(tmp_path)
    fakebin, out = tmp_path / 'fakebin', tmp_path / 'helper-out'
    fakebin.mkdir()
    out.mkdir()
    script = fakebin / 'pdftotext'
    script.write_text(SLOW_PDFTOTEXT.format(out=out))
    script.chmod(0o755)
    owner = tcp_listener()
    env = api_env(run, MAI_MANAGED_PARENT_PID=str(os.getpid()),
                  PATH=f'{fakebin}:{os.environ.get("PATH", "/usr/bin:/bin")}')
    proc, log = spawn_on_fd(run, owner, env=env)
    helper = None
    try:
        port = wait_event(proc, log, 'api_listening')['port']
        uploader = threading.Thread(target=_quiet_upload, args=(port, xobject_pdf('slow')), daemon=True)
        uploader.start()
        deadline = time.monotonic() + 15
        while not (out / 'helper.pid').exists() or not (out / 'helper.pid').read_text().strip():
            assert time.monotonic() < deadline, 'o auxiliar não começou'
            time.sleep(0.05)
        helper = int((out / 'helper.pid').read_text())
        time.sleep(0.2)
        assert _alive(helper)
        proc.kill()
        proc.wait(timeout=5)
        deadline = time.monotonic() + 2
        while _alive(helper) and time.monotonic() < deadline:
            time.sleep(0.02)
        assert not _alive(helper), 'auxiliar órfão sobreviveu ao SIGKILL do mai-api'
    finally:
        stop(proc)
        owner.close()
        if helper is not None and _alive(helper):
            os.kill(helper, signal.SIGKILL)


def test_dotenv_cannot_reach_the_process_protection(tmp_path):
    """C3: the protection runs before `.env` is read: a `.env` declaring another managing parent
    neither stops the process nor replaces the real environment."""
    run = run_dir(tmp_path)
    (run / '.env').write_text('MAI_MANAGED_PARENT_PID=1\n')
    owner = tcp_listener()
    proc, log = spawn_on_fd(run, owner, env=api_env(run, MAI_MANAGED_PARENT_PID=str(os.getpid())))
    try:
        wait_event(proc, log, 'api_listening')
        assert 'parent_gone' not in event_names(log)
        with pytest.raises(PermissionError):
            _read(f'/proc/{proc.pid}/environ')
    finally:
        stop(proc)
        owner.close()
    # without the real variable, a `.env` alone does not arm the managed-parent check either
    run2 = run_dir(tmp_path, 'run2')
    (run2 / '.env').write_text('MAI_MANAGED_PARENT_PID=1\n')
    owner = tcp_listener()
    proc, log = spawn_on_fd(run2, owner, env=api_env(run2))
    try:
        wait_event(proc, log, 'api_listening')
        assert 'parent_gone' not in event_names(log)
    finally:
        stop(proc)
        owner.close()


def test_protected_child_extracts_pdf_with_real_pdftotext(tmp_path):
    """N16.4 + N16.5: protection on, REAL Poppler `pdftotext` still extracts the ISBN (it can only
    reach the source through its own /proc/self/fd/<n>). OCR with real tesseract: R16.13 (Docker)."""
    if shutil.which('pdftotext') is None:
        pytest.fail('pdftotext (poppler-utils) ausente neste ambiente')
    run = run_dir(tmp_path)
    owner = tcp_listener()
    with provider_recorder() as (provider_url, queries):
        env = api_env(run, MAI_MANAGED_PARENT_PID=str(os.getpid()), MAI_OPENLIBRARY_BASE_URL=provider_url,
                      MAI_PROVIDER_TIMEOUT='2')
        proc, log = spawn_on_fd(run, owner, env=env)
        try:
            port = wait_event(proc, log, 'api_listening')['port']
            with pytest.raises(PermissionError):
                _read(f'/proc/{proc.pid}/environ')
            response = _upload(port, xobject_pdf(f'ISBN {ISBN}'))
            assert response.status_code == 201, response.text
        finally:
            stop(proc)
            owner.close()
    # real pdftotext read the pinned source: the provider was queried with the ISBN of the page
    assert any(ISBN in q for q in queries), queries


def _helper_fds(listing: str, script) -> dict[str, str]:
    """`ls -l /proc/<pid>/fd` of the fake helper; the shell's own handle on its script is dropped
    by TARGET (it is not inherited from mai-api)."""
    fds = {}
    for line in listing.splitlines():
        if ' -> ' in line:
            left, target = line.split(' -> ', 1)
            if target != str(script):
                fds[left.split()[-1]] = target
    return fds


def test_helper_never_receives_descriptors_mai_api_inherited(tmp_path):
    """Security (fix14 review, condition 1): descriptors that `mai-api` itself inherited WITHOUT
    close-on-exec (here a second socket and a file passed by its parent) never reach a helper."""
    run = run_dir(tmp_path)
    fakebin, out = tmp_path / 'fakebin', tmp_path / 'helper-out'
    fakebin.mkdir()
    out.mkdir()
    script = fakebin / 'pdftotext'
    script.write_text(FAKE_PDFTOTEXT.format(out=out, isbn=ISBN))
    script.chmod(0o755)
    owner = tcp_listener()
    extra_socket = tcp_listener()
    extra_file = (tmp_path / 'extra.txt').open('wb')  # closed below
    env = api_env(run, PATH=f'{fakebin}:{os.environ.get("PATH", "/usr/bin:/bin")}')
    fds_passed = (owner.fileno(), extra_socket.fileno(), extra_file.fileno())
    proc, log = spawn(run, ['--listen-fd', str(owner.fileno())], env=env, pass_fds=fds_passed)
    try:
        port = wait_event(proc, log, 'api_listening')['port']
        assert _upload(port, xobject_pdf('no text')).status_code == 201
    finally:
        stop(proc)
        for item in (owner, extra_socket, extra_file):
            item.close()
    n = (out / 'alias.txt').read_text().strip().rsplit('/', 1)[1]
    fds = _helper_fds((out / 'fds.txt').read_text(), script)
    assert set(fds) == {'0', '1', '2', n}, fds
    assert not any(t.startswith('socket:') or t.endswith('extra.txt') for t in fds.values()), fds


@pytest.mark.parametrize('point', ['protect_dumpable', 'protect_core_limit', 'protect_pdeathsig'])
def test_protection_failure_exits_before_anything_else(tmp_path, point):
    """Security (fix14 review, condition 2; C3): if `prctl`/`setrlimit` fail (injected in the
    failpoints build), the process exits at once with only `process_protection_failed`: no
    `.env`, no database, no listener served. The same variable is inert in the production build."""
    run = run_dir(tmp_path)
    owner = tcp_listener()
    env = api_env(run, MAI_MANAGED_PARENT_PID=str(os.getpid()), MAI_TEST_FAILPOINT=point)
    try:
        proc, log = spawn_on_fd(run, owner, env=env, binary=FAILPOINTS_BIN, create_db=False)
        try:
            code = proc.wait(timeout=15)
        finally:
            stop(proc)
        assert (code, event_names(log)) == (1, ['process_protection_failed'])
        assert not (run / 'test.db').exists()
    finally:
        owner.close()
    run2 = run_dir(tmp_path, 'production')
    owner = tcp_listener()
    try:
        proc, log = spawn_on_fd(run2, owner, env={**env, 'MAI_DB_PATH': str(run2 / 'test.db'),
                                                   'MAI_UPLOAD_DIR': str(run2 / 'uploads')})
        try:
            wait_event(proc, log, 'api_listening')
            assert 'process_protection_failed' not in event_names(log)
        finally:
            stop(proc)
    finally:
        owner.close()
