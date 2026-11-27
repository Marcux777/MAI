"""Slice 4 (REQ16), N16.3 / R16.14: `mai-api --listen-fd <n>` adopts the listening socket created
and held by the parent (the Qt `ManagedBackend`): no bind of its own, the descriptor is validated
(n >= 3, socket, TCP stream, listening, loopback) before anything is served, and `--listen-fd` is
exclusive with `--host`/`--port`. While the parent holds the socket nobody else can bind the port,
so a Bearer sent to `127.0.0.1:<port>` can only reach the child."""
import os
import signal
import socket
import subprocess

import httpx
import pytest
from conftest import TOKEN
from slice4_support import (
    assert_port_taken,
    event_names,
    run_dir,
    spawn,
    spawn_on_fd,
    stop,
    tcp_listener,
    wait_event,
)


def test_listen_fd_adopts_inherited_socket_and_reports_its_port(tmp_path):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    port = owner.getsockname()[1]
    assert os.get_blocking(owner.fileno())
    proc, log = spawn_on_fd(run, owner)
    try:
        event = wait_event(proc, log, 'api_listening')
        assert event == {'level': 'INFO', 'event': 'api_listening', 'port': port}
        base = f'http://127.0.0.1:{port}'
        with httpx.Client(base_url=base, timeout=5, trust_env=False) as anon:
            assert anon.get('/health').json() == {'status': 'ok', 'db': 'ok'}
            assert anon.get('/system/config').status_code == 401
        with httpx.Client(base_url=base, timeout=5, trust_env=False,
                          headers={'Authorization': f'Bearer {TOKEN}'}) as client:
            cfg = client.get('/system/config')
            assert cfg.status_code == 200, cfg.text
            assert (cfg.json()['api_host'], cfg.json()['api_port']) == ('127.0.0.1', port)
        # the child put the SHARED open file description in non-blocking mode (it adopted it)
        assert not os.get_blocking(owner.fileno())
        # while the parent holds the socket, a third party cannot take the port
        for reuse in (None, socket.SO_REUSEADDR, socket.SO_REUSEPORT):
            assert_port_taken(port, reuse)
        proc.send_signal(signal.SIGINT)
        assert proc.wait(timeout=10) == 0
        # the child is gone, the parent still holds it: the port is still not available
        assert_port_taken(port)
    finally:
        stop(proc)
        owner.close()
    text = log.read_text()
    assert TOKEN not in text and str(tmp_path) not in text
    assert 'process_completed' in event_names(log)


@pytest.mark.parametrize('sig', [signal.SIGINT, signal.SIGKILL])
def test_listen_fd_port_stays_taken_after_the_child_dies(tmp_path, sig):
    """C2: whatever way the child ends (graceful SIGINT or SIGKILL), it never `shutdown()`s the
    shared listener: while the parent holds it the port stays taken, and a new connection is
    still queued by the kernel (LISTEN) and left unanswered."""
    run = run_dir(tmp_path)
    owner = tcp_listener()
    port = owner.getsockname()[1]
    proc, log = spawn_on_fd(run, owner)
    try:
        wait_event(proc, log, 'api_listening')
        with httpx.Client(base_url=f'http://127.0.0.1:{port}', timeout=5, trust_env=False) as c:
            assert c.get('/health').status_code == 200
        proc.send_signal(sig)
        proc.wait(timeout=10)
        for reuse in (None, socket.SO_REUSEADDR, socket.SO_REUSEPORT):
            assert_port_taken(port, reuse)
        with socket.create_connection(('127.0.0.1', port), timeout=2) as conn:
            conn.settimeout(0.5)
            conn.sendall(b'GET /health HTTP/1.1\r\nHost: x\r\n\r\n')
            with pytest.raises(TimeoutError):
                conn.recv(1)
    finally:
        stop(proc)
        owner.close()


def _invalid_descriptor(case, tmp_path, keep):
    """Returns (argv fd, fds to pass, stdin) for one invalid `--listen-fd` input."""
    if case == 'regular_file':
        fh = (tmp_path / 'not-a-socket').open('wb')  # closed by the caller (keep)
        keep.append(fh)
        return fh.fileno(), (fh.fileno(),), subprocess.DEVNULL
    if case == 'udp':
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.bind(('127.0.0.1', 0))
    elif case == 'not_listening':
        s = tcp_listener(listen=False)
    elif case == 'any_address':
        s = tcp_listener('0.0.0.0')
    elif case == 'unix_stream':
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.bind(str(tmp_path / 'u.sock'))
        s.listen(4)
    elif case == 'stdio_fd':
        # a VALID loopback listener, but on fd 0: n >= 3 is required
        s = tcp_listener()
        keep.append(s)
        return 0, (), s.fileno()
    elif case == 'closed_fd':
        return 50, (), subprocess.DEVNULL
    else:
        raise AssertionError(case)
    keep.append(s)
    return s.fileno(), (s.fileno(),), subprocess.DEVNULL


@pytest.mark.parametrize('case', ['regular_file', 'udp', 'not_listening', 'any_address',
                                  'unix_stream', 'stdio_fd', 'closed_fd'])
def test_listen_fd_invalid_descriptor_is_refused_without_serving(tmp_path, case):
    run = run_dir(tmp_path)
    keep = []
    try:
        fd, pass_fds, stdin = _invalid_descriptor(case, tmp_path, keep)
        proc, log = spawn(run, ['--listen-fd', str(fd)], pass_fds=pass_fds, stdin=stdin, create_db=False)
        try:
            code = proc.wait(timeout=15)
        finally:
            stop(proc)
        names = event_names(log)
        assert code != 0, names
        assert 'listen_fd_invalid' in names, names
        assert 'api_listening' not in names, names
        # refused before serving anything: the database was never opened
        assert not (run / 'test.db').exists()
    finally:
        for item in keep:
            item.close()


@pytest.mark.parametrize('extra', [['--port', '0'], ['--host', '127.0.0.1'],
                                   ['--host', '127.0.0.1', '--port', '0']])
def test_listen_fd_conflicts_with_host_or_port(tmp_path, extra):
    run = run_dir(tmp_path)
    owner = tcp_listener()
    try:
        proc, log = spawn_on_fd(run, owner, extra, create_db=False)
        try:
            code = proc.wait(timeout=15)
        finally:
            stop(proc)
        names = event_names(log)
        assert code != 0, names
        assert 'listen_fd_conflict' in names, names
        assert 'api_listening' not in names and not (run / 'test.db').exists(), names
    finally:
        owner.close()
