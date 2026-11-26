"""ManagedBackend contract (spec rev. 13, REQ16 MB1-MB11) against the real Rust `mai-api`
(`--listen-fd`) and the `mai-fake-api` double, plus the Security conditions C1 (check + connect
under one lock), C6 (test variables only through the constructor) and C9 (log validation)."""
from __future__ import annotations

import json
import os
import re
import signal
import socket
import stat
import subprocess
import sys
import textwrap
import threading
import time
from pathlib import Path

import pytest
from mb_support import (
    API_BIN,
    FAILPOINTS_BIN,
    FAKE_BIN,
    ROOT,
    CallQueue,
    alive,
    bearer_requests,
    http_get,
    http_post_json,
    recorded,
    substitute_listener,
    wait_until,
)

from mai_qt import managed_backend as mb
from mai_qt import managed_config as mc

HEX64 = re.compile(r'\b[0-9a-f]{64}\b')


class Spy:
    """Wraps `subprocess.Popen` to record every launch (argv and keyword arguments)."""

    def __init__(self, monkeypatch):
        self.calls: list[tuple[list, dict]] = []
        real = subprocess.Popen
        spy = self

        class _Popen(real):
            def __init__(self, args, *a, **kw):
                spy.calls.append((list(args), dict(kw)))
                super().__init__(args, *a, **kw)

        monkeypatch.setattr(subprocess, 'Popen', _Popen)

    def launches_of(self, binary: Path) -> list[tuple[list, dict]]:
        return [(a, k) for a, k in self.calls if a and a[0] == str(binary)]


@pytest.fixture
def launch(monkeypatch):
    created: list[mb.ManagedBackend] = []

    def make(binary: Path = API_BIN, *, confirm: bool = True, config: mc.ManagedConfig | None = None, **kw):
        monkeypatch.setenv('MAI_API_BIN', str(binary))
        cfg = config or mc.ManagedConfig(mc.ManagedPaths.default())
        if confirm and cfg.db_status().kind == 'choice_required':
            cfg.confirm_new_database(cfg.db_status().path)
        queue = kw.pop('dispatch', None) or CallQueue()
        backend = mb.ManagedBackend(cfg, dispatch=queue, **kw)
        backend.test_queue = queue
        created.append(backend)
        return backend

    yield make
    for backend in created:
        backend.stop()


@pytest.fixture
def spy(monkeypatch) -> Spy:
    return Spy(monkeypatch)


def _start_error(backend) -> mc.BackendStartError:
    with pytest.raises(mc.BackendStartError) as err:
        backend.start()
    return err.value


def _assert_sanitized(err: Exception, *secrets: str) -> None:
    text = str(err)
    assert '/' not in text and not HEX64.search(text), text
    for secret in secrets:
        assert secret not in text


# ------------------------------------------------------------------------------------------- MB1
def test_mb_binary_never_from_path(isolated, monkeypatch, tmp_path):
    bindir = tmp_path / 'pathbin'
    bindir.mkdir()
    planted = bindir / 'mai-api'
    planted.write_bytes(FAKE_BIN.read_bytes())
    planted.chmod(0o755)
    monkeypatch.setenv('PATH', f'{bindir}:{os.environ.get("PATH", "")}')
    resolved = mb.resolve_binary()
    assert resolved in (ROOT / 'rust/target/release/mai-api', ROOT / 'rust/target/debug/mai-api'), resolved
    assert resolved != planted and resolved != Path(sys.executable)
    # MAI_API_BIN: only absolute, only outside the frozen package
    monkeypatch.setenv('MAI_API_BIN', 'rust/target/debug/mai-api')
    with pytest.raises(mc.BackendStartError) as err:
        mb.resolve_binary()
    assert err.value.category == 'BACKEND_BINARY_MISSING'
    monkeypatch.setenv('MAI_API_BIN', str(API_BIN))
    assert mb.resolve_binary() == API_BIN
    meipass = tmp_path / 'meipass'
    (meipass / 'bin').mkdir(parents=True)
    frozen_bin = meipass / 'bin/mai-api'
    frozen_bin.write_bytes(FAKE_BIN.read_bytes())
    frozen_bin.chmod(0o755)
    monkeypatch.setattr(sys, 'frozen', True, raising=False)
    monkeypatch.setattr(sys, '_MEIPASS', str(meipass), raising=False)
    assert mb.resolve_binary() == frozen_bin  # MAI_API_BIN ignored when frozen


@pytest.mark.parametrize('kind', ['script', 'not_executable', 'directory', 'symlink', 'missing'])
def test_mb_rejects_non_elf_binary(isolated, launch, spy, tmp_path, kind):
    target = tmp_path / 'bad-mai-api'
    if kind == 'script':
        target.write_text('#!/bin/sh\nexit 0\n')
        target.chmod(0o755)
    elif kind == 'not_executable':
        target.write_bytes(FAKE_BIN.read_bytes())
        target.chmod(0o644)
    elif kind == 'directory':
        target.mkdir()
    elif kind == 'symlink':
        target.symlink_to(FAKE_BIN)
    backend = launch(target, test_env={'MAI_FAKE_MODE': 'ok'})
    err = _start_error(backend)
    assert err.category == 'BACKEND_BINARY_MISSING'
    assert spy.calls == [] and backend.state is mb.BackendState.FAILED
    _assert_sanitized(err, str(tmp_path))


# ------------------------------------------------------------------------------------------- MB2
def test_mb_token_fresh_per_start_and_not_in_argv(isolated, launch, spy):
    backend = launch()
    gen1 = backend.start()
    assert re.fullmatch(r'[0-9a-f]{64}', gen1.token)
    argv, kw = spy.launches_of(API_BIN)[-1]
    assert argv == [str(API_BIN), '--listen-fd', argv[2]] and gen1.token not in ' '.join(argv)
    with open(f'/proc/{backend.child_pid}/cmdline', 'rb') as fh:
        assert gen1.token.encode() not in fh.read()
    assert gen1.token not in ''.join(os.environ.values())
    assert kw['env']['MAI_API_TOKEN'] == gen1.token
    assert http_get(gen1.port, '/system/config')[0] == 401
    assert http_get(gen1.port, '/system/config', gen1.token)[0] == 200
    backend.stop()
    assert backend.generation is None
    gen2 = backend.start()
    assert gen2.token != gen1.token and gen2.number == gen1.number + 1
    assert http_get(gen2.port, '/system/config', gen1.token)[0] == 401
    assert http_get(gen2.port, '/system/config', gen2.token)[0] == 200
    assert gen2.token not in repr(gen2)


def test_mb_child_environ_unreadable_and_allowlisted(isolated, launch, spy, monkeypatch):
    monkeypatch.setenv('SECRET_SENTINEL', 'sentinel-6d0a')
    monkeypatch.setenv('HTTP_PROXY', 'http://127.0.0.1:9')
    monkeypatch.setenv('LD_PRELOAD', '')
    backend = launch()
    backend.start()
    with pytest.raises(PermissionError), open(f'/proc/{backend.child_pid}/environ', 'rb') as fh:
        fh.read()
    env = spy.launches_of(API_BIN)[-1][1]['env']
    assert set(env) <= set(mc.CHILD_ENV_PASSTHROUGH) | set(mc.CHILD_ENV_EXPLICIT), env.keys()
    assert 'sentinel-6d0a' not in env.values() and 'HTTP_PROXY' not in env and 'LD_PRELOAD' not in env
    assert env['MAI_MANAGED_PARENT_PID'] == str(os.getpid())


# ------------------------------------------------------------------------------------------- MB3
def test_mb_hostile_dotenv_in_launch_cwd_is_neutralized(isolated, launch):
    (isolated.cwd / '.env').write_text(
        'MAI_BEHIND_TLS_PROXY=1\nMAI_EXPOSE_FULL_PATHS=1\nMAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1\n'
        'MAI_ADMIN_PASSWORD=Hostile-Pass-0123456789!\nMAI_DB_PATH=/tmp/hostile.db\n'
        'MAI_QT_THEME=hostile.xml\nMAI_ORGANIZER_TEMPLATE=HOSTILE\n')
    backend = launch()
    gen = backend.start()
    status, body = http_get(gen.port, '/system/config', gen.token)
    assert status == 200, body
    cfg = json.loads(body)
    assert cfg['db_path'] == str(mc.ManagedPaths.default().default_db_path)
    assert cfg['paths_redacted'] is False
    assert cfg['qt_theme'] != 'hostile.xml' and cfg['organizer_template'] != 'HOSTILE', cfg
    assert http_post_json(gen.port, '/auth/login', {'username': 'mai', 'password': 'Hostile-Pass-0123456789!'}) == 401
    assert not Path('/tmp/hostile.db').exists()


def test_mb_refuses_dotenv_in_backend_dir(isolated, launch, spy):
    backend = launch()
    backend.config.prepare_launch()
    (mc.ManagedPaths.default().backend_dir / '.env').write_text('MAI_ADMIN_PASSWORD=x\n')
    err = _start_error(backend)
    assert err.category == 'BACKEND_ENV_FILE_PRESENT' and spy.calls == []


# ---------------------------------------------------------------------------------- MB3/MB5, C1
def test_mb_inherited_listener_readiness_and_port_match(isolated, launch, spy):
    backend = launch()
    gen = backend.start()
    argv, kw = spy.launches_of(API_BIN)[-1]
    fd = int(argv[2])
    assert kw['pass_fds'] == (fd,)
    assert gen.port == backend.listener_port and backend.state is mb.BackendState.RUNNING
    assert http_get(gen.port, '/health') == (200, b'{"status":"ok","db":"ok"}')
    with pytest.raises(OSError):
        substitute_listener(gen.port).close()


def test_mb_wrong_port_in_event_kills_child(isolated, launch):
    backend = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'wrong_port'})
    err = _start_error(backend)
    assert err.category == 'BACKEND_START_FAILED'
    assert backend.child_pid is None or not alive(backend.child_pid)
    assert backend.state is mb.BackendState.FAILED and backend.generation is None


def test_mb_child_exit_after_announce_substitute_gets_zero_bearers(isolated, launch, tmp_path):
    record = tmp_path / 'record.jsonl'
    seen_port = {}

    def on_announced(port):
        seen_port['port'] = port
        with pytest.raises(OSError):  # the Qt still holds the listening socket
            substitute_listener(port).close()

    backend = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'announce_then_exit'},
                     hooks=mb.Hooks(on_announced=on_announced))
    err = _start_error(backend)
    assert err.category == 'BACKEND_EXITED' and 'port' in seen_port
    stale = mb.Generation(number=1, port=seen_port['port'], token='f' * 64)
    _substitute_gets_zero_bearers(backend, stale, record)

    # same with a RUNNING real child that dies: the stale generation never reaches the substitute
    real = launch()
    gen = real.start()
    os.kill(real.child_pid, signal.SIGKILL)
    wait_until(lambda: real.state is mb.BackendState.EXITED, what='geração invalidada')
    _substitute_gets_zero_bearers(real, gen, tmp_path / 'record2.jsonl')


def _substitute_gets_zero_bearers(backend, generation, record: Path) -> None:
    sock = substitute_listener(generation.port)  # the Qt closed it: a third party takes the port
    fake = subprocess.Popen([str(FAKE_BIN), '--listen-fd', str(sock.fileno())], pass_fds=(sock.fileno(),),
                            env={'MAI_FAKE_MODE': 'record', 'MAI_FAKE_RECORD': str(record)},
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 3
        attempts = 0
        while time.monotonic() < deadline:  # 3 s of "UI actions"
            with pytest.raises(mb.BackendUnavailable):
                conn = backend.connect(generation, timeout=1)
                conn.sendall(f'GET /books HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {generation.token}\r\n\r\n'.encode())
            attempts += 1
            time.sleep(0.05)
        assert attempts > 10
        assert http_get(generation.port, '/health')[0] == 200  # the substitute is really there
        time.sleep(0.2)
        assert bearer_requests(record) == [], recorded(record)
    finally:
        fake.kill()
        fake.wait()
        sock.close()


def test_c1_check_and_connect_hold_off_the_listener_close(isolated, launch, tmp_path):
    """C1: the child exits between the revalidation and the `connect`. The listening socket is only
    closed under the exclusive lock, so meanwhile nobody else can take the port, and the Bearer
    sent on the resulting connection never reaches a third party."""
    paused, release = threading.Event(), threading.Event()

    def after_check():
        paused.set()
        assert release.wait(20)

    backend = launch(hooks=mb.Hooks(after_check=after_check))
    gen = backend.start()
    record = tmp_path / 'record.jsonl'
    outcome = {}

    def client():
        try:
            conn = backend.connect(gen, timeout=2)
            conn.settimeout(3)
            conn.sendall(f'GET /system/config HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {gen.token}\r\n\r\n'.encode())
            outcome['reply'] = conn.recv(100)
            conn.close()
        except Exception as exc:  # noqa: BLE001 (the outcome is asserted below)
            outcome['error'] = type(exc).__name__

    worker = threading.Thread(target=client)
    worker.start()
    assert paused.wait(10)
    pid = backend.child_pid
    os.kill(pid, signal.SIGKILL)
    wait_until(lambda: not alive(pid), what='filho morto')
    stolen = None
    fake = None
    deadline = time.monotonic() + 1.5
    while time.monotonic() < deadline and stolen is None:
        try:
            stolen = substitute_listener(gen.port)
        except OSError:
            time.sleep(0.02)
    if stolen is not None:  # only possible if the close did not wait for the lock (C1 broken)
        fake = subprocess.Popen([str(FAKE_BIN), '--listen-fd', str(stolen.fileno())], pass_fds=(stolen.fileno(),),
                                env={'MAI_FAKE_MODE': 'record', 'MAI_FAKE_RECORD': str(record)},
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        wait_until(lambda: http_get(gen.port, '/health')[0] == 200, what='substituto no ar')
    release.set()
    worker.join(10)
    try:
        assert stolen is None, 'a porta foi tomada com a verificação já aprovada'
        assert outcome.get('reply', b'') == b'', outcome
        wait_until(lambda: backend.state is mb.BackendState.EXITED, what='geração invalidada')
        # now the port is free; a substitute gets nothing from the stale generation
        _substitute_gets_zero_bearers(backend, gen, tmp_path / 'after.jsonl')
        assert bearer_requests(record) == []
    finally:
        if fake is not None:
            fake.kill()
            fake.wait()
        if stolen is not None:
            stolen.close()


def test_mb_never_adopts_preexisting_server(isolated, launch, tmp_path):
    record = tmp_path / 'preexisting.jsonl'
    pre = socket.socket()
    pre.bind(('127.0.0.1', 0))
    pre.listen(16)
    fake = subprocess.Popen([str(FAKE_BIN), '--listen-fd', str(pre.fileno())], pass_fds=(pre.fileno(),),
                            env={'MAI_FAKE_MODE': 'record', 'MAI_FAKE_RECORD': str(record)},
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        wait_until(lambda: http_get(pre.getsockname()[1], '/health')[0] == 200, what='servidor pré-existente')
        record.unlink()
        backend = launch()
        gen = backend.start()
        assert gen.port != pre.getsockname()[1]
        backend.stop()
        time.sleep(0.2)
        assert recorded(record) == []
        assert not hasattr(mb, 'api_is_up')
    finally:
        fake.kill()
        fake.wait()
        pre.close()


# ------------------------------------------------------------------------------------- MB4, C9
def test_mb_stderr_flood_is_drained_and_log_sanitized(isolated, launch):
    backend = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'stderr_flood'})
    gen = backend.start()
    assert backend.state is mb.BackendState.RUNNING and gen.port == backend.listener_port
    log = mc.ManagedPaths.default().logs_dir / 'backend.log'
    rotated = log.with_name('backend.log.1')
    backend.stop()
    for f in (log, rotated):
        assert stat.S_IMODE(f.stat().st_mode) == 0o600, f
        assert f.stat().st_size <= 1024 * 1024, f
    lines = rotated.read_text().splitlines() + log.read_text().splitlines()
    rows = [json.loads(line) for line in lines]
    assert 'x' * 32 not in rotated.read_text() + log.read_text()
    unstructured = [r for r in rows if r.get('event') == 'unstructured_stderr']
    assert unstructured and all(set(r) == {'event', 'bytes'} and 0 < r['bytes'] <= 4096 for r in unstructured)
    assert {'level': 'INFO', 'event': 'api_listening', 'port': gen.port} in rows
    assert all(set(r) <= {'level', 'event', 'port', 'code'} for r in rows if r.get('event') != 'unstructured_stderr')


@pytest.mark.parametrize('line,expected', [
    (b'{"level":"INFO","event":"api_listening","port":5000}\n', {'level': 'INFO', 'event': 'api_listening', 'port': 5000}),
    (b'{"level":"WARN","event":"delete_disk_refused","code":"E_PATH_OUTSIDE_ROOTS"}\n',
     {'level': 'WARN', 'event': 'delete_disk_refused', 'code': 'E_PATH_OUTSIDE_ROOTS'}),
    (b'{"level":"INFO","event":"x","path":"/home/u"}\n', None),          # extra key
    (b'{"level":"INFO /home/u","event":"x"}\n', None),                  # C9: level value
    (b'{"level":"WARN","event":"x","code":"/home/u/secret"}\n', None),  # C9: code value
    (b'{"level":"INFO","event":"Not_Valid"}\n', None),
    (b'{"level":"INFO","event":"x","port":"80"}\n', None),
    (b'{"level":"INFO","event":"x","port":true}\n', None),
    (b'{"level":"INFO","event":"x","port":70000}\n', None),
    (b'{"event":"x"}\n', None),                                         # level required
    (b'["level","INFO"]\n', None),
    (b'token 0123 /home/user\n', None),
    (b'\xff\xfe\n', None),
])
def test_c9_stderr_lines_are_validated_field_by_field(line, expected):
    got = mb.sanitize_stderr_line(line, continuation=False)
    assert got == (expected or {'event': 'unstructured_stderr', 'bytes': len(line.rstrip(b'\n'))})
    # a continuation chunk of an over-long line is never trusted
    assert mb.sanitize_stderr_line(line, continuation=True)['event'] == 'unstructured_stderr'


# ------------------------------------------------------------------------------------- MB6, MB7
def test_mb_shutdown_sigint_then_sigkill(isolated, launch):
    backend = launch()
    gen = backend.start()
    pid = backend.child_pid
    started = time.monotonic()
    backend.stop()
    assert time.monotonic() - started < 5 and backend.last_exit_code == 0  # graceful SIGINT
    assert not alive(pid) and backend.generation is None and backend.state is mb.BackendState.STOPPED
    substitute_listener(gen.port).close()  # the socket was closed after the child ended
    log = (mc.ManagedPaths.default().logs_dir / 'backend.log').read_text()
    assert '"process_completed"' in log

    # a child that ignores SIGINT is SIGKILLed after the 5 s grace
    previous = signal.signal(signal.SIGINT, signal.SIG_IGN)  # inherited by the exec'd fake
    try:
        stubborn = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'ok'})
        stubborn.start()
    finally:
        signal.signal(signal.SIGINT, previous)
    started = time.monotonic()
    stubborn.stop()
    elapsed = time.monotonic() - started
    assert 4.8 <= elapsed < 8 and stubborn.last_exit_code == -signal.SIGKILL, (elapsed, stubborn.last_exit_code)


PARENT = textwrap.dedent('''
    import sys, time
    sys.path.insert(0, sys.argv[1])
    from mai_qt import managed_backend as mb, managed_config as mc
    cfg = mc.ManagedConfig(mc.ManagedPaths.default())
    cfg.confirm_new_database(cfg.db_status().path)
    backend = mb.ManagedBackend(cfg, dispatch=lambda fn: None)
    backend.start()
    print(backend.child_pid, flush=True)
    time.sleep(600)
''')


def test_mb_parent_death_leaves_no_orphan(isolated, monkeypatch):
    monkeypatch.setenv('MAI_API_BIN', str(API_BIN))
    parent = subprocess.Popen([sys.executable, '-I', '-c', PARENT, str(ROOT / 'src')], stdout=subprocess.PIPE, text=True)
    child = None
    try:
        child = int(parent.stdout.readline())
        assert alive(child)
        parent.kill()
        parent.wait(5)
        deadline = time.monotonic() + 2
        while alive(child) and time.monotonic() < deadline:
            time.sleep(0.02)
        assert not alive(child), 'filho órfão'
    finally:
        if parent.poll() is None:
            parent.kill()
            parent.wait()
        if child is not None and alive(child):
            os.kill(child, signal.SIGKILL)


# ------------------------------------------------------------------------------------ MB8, MB10
def test_mb_restarts_once_then_requires_user(isolated, launch):
    backend = launch()
    events = []
    backend.add_listener(lambda name, info: events.append(name))
    gen1 = backend.start()
    os.kill(backend.child_pid, signal.SIGKILL)
    backend.test_queue.drain()
    gen2 = backend.generation
    assert backend.state is mb.BackendState.RUNNING and gen2 is not gen1
    assert (gen2.number, gen2.token != gen1.token, gen2.port != gen1.port) == (gen1.number + 1, True, True)
    assert http_get(gen2.port, '/health')[0] == 200
    os.kill(backend.child_pid, signal.SIGKILL)  # second crash within 60 s
    backend.test_queue.drain()
    assert backend.state is mb.BackendState.RESTART_REQUIRED and backend.generation is None
    assert events.count('exited') == 2 and 'restart_required' in events
    gen3 = backend.restart()  # the user's "Reiniciar"
    assert backend.state is mb.BackendState.RUNNING and gen3.number == gen2.number + 1


def test_mb_start_failure_categories_are_sanitized(isolated, launch, monkeypatch, tmp_path):
    cases = []
    b = launch(tmp_path / 'nope')
    cases.append(('BACKEND_BINARY_MISSING', None, _start_error(b)))
    b = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'never_announce'}, start_timeout=1.5)
    cases.append(('BACKEND_START_TIMEOUT', None, _start_error(b)))
    b = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'wrong_port'})
    cases.append(('BACKEND_START_FAILED', None, _start_error(b)))
    b = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'exit_code:7'})
    cases.append(('BACKEND_EXITED', 7, _start_error(b)))
    # the same database already served by another instance (worker flock)
    first = launch()
    first.start()
    other_paths = mc.ManagedPaths(data_dir=isolated.root / 'other-data', cache_dir=isolated.root / 'other-cache',
                                  config_file=isolated.root / 'other.conf')
    other = mc.ManagedConfig(other_paths)
    db = mc.ManagedPaths.default().default_db_path
    wait_until(db.exists, what='banco criado')
    other.confirm_existing_database(db, python_app_closed=True, backup_made=True)
    b = launch(config=other)
    cases.append(('BACKEND_DB_LOCKED', None, _start_error(b)))
    first.stop()
    monkeypatch.setattr(mb, '_probe_health', lambda port, timeout: False)
    b = launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'ok'}, start_timeout=1.5)
    cases.append(('BACKEND_HEALTH_FAILED', None, _start_error(b)))
    for category, code, err in cases:
        assert (err.category, err.exit_code) == (category, code), (category, str(err))
        assert str(err) == (category if code is None else f'{category} ({code})')
        _assert_sanitized(err, str(isolated.root))


# ------------------------------------------------------------------------------- MB3/C1, MB11
def test_mb_popen_main_thread_pass_fds_without_preexec(isolated, launch, spy):
    backend = launch()
    failure = {}

    def off_main():
        try:
            backend.start()
        except RuntimeError as exc:
            failure['error'] = str(exc)

    t = threading.Thread(target=off_main)
    t.start()
    t.join(10)
    assert 'error' in failure and spy.calls == []
    gen = backend.start()
    argv, kw = spy.launches_of(API_BIN)[-1]
    fd = int(argv[2])
    assert kw.get('preexec_fn') is None and kw['close_fds'] is True and kw['pass_fds'] == (fd,)
    assert (kw['stdin'], kw['stdout'], kw['stderr']) == (subprocess.DEVNULL, subprocess.DEVNULL, subprocess.PIPE)
    assert kw['cwd'] == str(mc.ManagedPaths.default().backend_dir) and kw['umask'] == 0o077
    assert not os.get_inheritable(fd)
    # C1: the listener is not inheritable: another subprocess of the Qt never receives it
    listener = f'socket:[{os.fstat(fd).st_ino}]'
    out = subprocess.run(['ls', '-l', '/proc/self/fd'], check=True, close_fds=False, capture_output=True, text=True).stdout
    assert listener not in out, out
    source = Path(mb.__file__).read_text() + Path(mc.__file__).read_text()
    assert 'preexec_fn' not in source and 'os.fork' not in source
    assert http_get(gen.port, '/health')[0] == 200


def test_mb_qt_process_not_dumpable(isolated):
    script = 'import sys,time; sys.path.insert(0, sys.argv[1]); {} ; print("ready", flush=True); time.sleep(60)'
    procs = {}
    for name, call in (('control', 'pass'), ('protected', 'from mai_qt.managed_backend import protect_qt_process; protect_qt_process()')):
        procs[name] = subprocess.Popen([sys.executable, '-I', '-c', script.format(call), str(ROOT / 'src')],
                                       stdout=subprocess.PIPE, text=True, env={**os.environ, 'PROBE': '1'})
        assert procs[name].stdout.readline().strip() == 'ready'
    try:
        with open(f'/proc/{procs["control"].pid}/environ', 'rb') as fh:
            assert b'PROBE=1' in fh.read()
        with pytest.raises(PermissionError), open(f'/proc/{procs["protected"].pid}/environ', 'rb') as fh:
            fh.read()
        with open(f'/proc/{procs["protected"].pid}/limits') as fh:
            core = [ln.split()[4:6] for ln in fh if ln.startswith('Max core file size')]
        assert core == [['0', '0']]
    finally:
        for p in procs.values():
            p.kill()
            p.wait()


def test_mb_credentials_absent_from_artifacts(isolated, launch, spy, monkeypatch, tmp_path):
    sentinel = 'sentinel-qt-token-9f4e7a'
    monkeypatch.setenv('MAI_API_TOKEN', sentinel)
    creds = mc.take_process_credentials()
    assert 'MAI_API_TOKEN' not in os.environ and creds.api_token == sentinel
    errors = []
    ok = launch(config=mc.ManagedConfig(mc.ManagedPaths.default(), credentials=creds))
    gen = ok.start()
    assert http_get(gen.port, '/system/config', sentinel)[0] == 401  # the Qt token is not the child's
    os.kill(ok.child_pid, signal.SIGKILL)
    wait_until(lambda: ok.state is mb.BackendState.EXITED, what='saída')
    for mode in ('exit_code:3', 'wrong_port', 'announce_then_exit'):
        errors.append(_start_error(launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': mode})))
    ok.stop()
    tokens = [kw['env']['MAI_API_TOKEN'] for _, kw in spy.calls] + [sentinel]
    assert len(tokens) >= 5
    for err in errors:
        _assert_sanitized(err, *tokens)
    for argv, _ in spy.calls:
        assert not any(t in ' '.join(argv) for t in tokens)
    paths = mc.ManagedPaths.default()
    for top in (paths.data_dir, paths.cache_dir, paths.config_file.parent, Path(isolated.root), tmp_path):
        for f in Path(top).rglob('*'):
            if f.is_file() and not f.is_symlink():
                data = f.read_bytes()
                for t in tokens:
                    assert t.encode() not in data, f


# ------------------------------------------------------------------------------------------- C6
def test_c6_test_variables_only_through_the_constructor(isolated, launch, monkeypatch):
    # from the environment: never passed (the fake has no mode and exits 2)
    monkeypatch.setenv('MAI_FAKE_MODE', 'ok')
    err = _start_error(launch(FAKE_BIN))
    assert (err.category, err.exit_code) == ('BACKEND_EXITED', 2)
    monkeypatch.delenv('MAI_FAKE_MODE')
    # a failpoint set only in the environment does not reach the failpoints binary...
    monkeypatch.setenv('MAI_TEST_FAILPOINT', 'staging_lock_open')
    monkeypatch.setenv('MAI_TEST_FAILPOINT_ACTION', 'exit')
    b = launch(FAILPOINTS_BIN)
    b.start()
    b.stop()
    for key in ('MAI_TEST_FAILPOINT', 'MAI_TEST_FAILPOINT_ACTION'):
        monkeypatch.delenv(key)
    # ...but through the constructor it does (the control exits with 86 before announcing)
    err = _start_error(launch(FAILPOINTS_BIN, test_env={'MAI_TEST_FAILPOINT': 'staging_lock_open',
                                                        'MAI_TEST_FAILPOINT_ACTION': 'exit'}))
    assert (err.category, err.exit_code) == ('BACKEND_EXITED', 86)
    assert launch(FAKE_BIN, test_env={'MAI_FAKE_MODE': 'ok'}).start().port > 0
    # only MAI_FAKE_* / MAI_TEST_*; never settings; refused in the frozen package
    cfg = mc.ManagedConfig(mc.ManagedPaths.default())
    for bad in ({'MAI_API_TOKEN': 'x'}, {'PATH': '/tmp'}, {'MAI_DB_PATH': '/x'}, {'LD_PRELOAD': '/x'}):
        with pytest.raises(ValueError):
            mb.ManagedBackend(cfg, dispatch=CallQueue(), test_env=bad)
    with pytest.raises(ValueError):
        cfg.set('backend/test_env', 'MAI_FAKE_MODE=ok')
    monkeypatch.setattr(sys, 'frozen', True, raising=False)
    with pytest.raises(ValueError):
        mb.ManagedBackend(cfg, dispatch=CallQueue(), test_env={'MAI_FAKE_MODE': 'ok'})
    with pytest.raises(ValueError):
        mb.ManagedBackend(cfg, dispatch=CallQueue(), hooks=mb.Hooks())


def test_qt_dispatcher_runs_calls_on_the_main_thread(isolated):
    from PySide6.QtCore import QCoreApplication
    app = QCoreApplication.instance() or QCoreApplication([])
    dispatch = mb.QtDispatcher()
    ran = []
    t = threading.Thread(target=lambda: dispatch(lambda: ran.append(threading.current_thread())))
    t.start()
    t.join(5)
    deadline = time.monotonic() + 5
    while not ran and time.monotonic() < deadline:
        app.processEvents()
        time.sleep(0.01)
    assert ran == [threading.main_thread()]
