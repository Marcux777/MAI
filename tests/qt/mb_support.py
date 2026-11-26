"""Helpers for the ManagedBackend tests (tests/qt). Not named `conftest` on purpose: the contract
suite imports its own `conftest` module by name."""
from __future__ import annotations

import json
import os
import socket
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
API_BIN = ROOT / 'rust/target/debug/mai-api'
FAILPOINTS_BIN = ROOT / 'rust/target/failpoints/debug/mai-api'
FAKE_BIN = ROOT / 'rust/target/debug/mai-fake-api'


class CallQueue:
    """Test dispatcher: calls posted from any thread run only when the test (main thread) drains."""

    def __init__(self) -> None:
        self._calls: list = []
        self._cond = threading.Condition()

    def __call__(self, fn) -> None:
        with self._cond:
            self._calls.append(fn)
            self._cond.notify_all()

    def drain(self, timeout: float = 10.0) -> int:
        """Waits for at least one posted call, then runs every queued call on this thread."""
        deadline = time.monotonic() + timeout
        with self._cond:
            while not self._calls:
                left = deadline - time.monotonic()
                assert left > 0, 'nenhuma chamada despachada a tempo'
                self._cond.wait(left)
            calls, self._calls = self._calls, []
        for fn in calls:
            fn()
        return len(calls)


def alive(pid: int) -> bool:
    try:
        with open(f'/proc/{pid}/stat', 'rb') as fh:
            state = fh.read().rsplit(b')', 1)[1].split()[0]
    except FileNotFoundError:
        return False
    return state not in (b'Z', b'X')


def wait_until(predicate, timeout: float = 10.0, what: str = 'condição') -> None:
    deadline = time.monotonic() + timeout
    while not predicate():
        assert time.monotonic() < deadline, f'{what} não ocorreu em {timeout} s'
        time.sleep(0.02)


def http_get(port: int, path: str, token: str | None = None, timeout: float = 5.0) -> tuple[int, bytes]:
    """Plain HTTP/1.1 GET to 127.0.0.1:<port> (no proxy, no environment)."""
    with socket.create_connection(('127.0.0.1', port), timeout=timeout) as sock:
        auth = f'Authorization: Bearer {token}\r\n' if token else ''
        sock.sendall(f'GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Connection: close\r\n\r\n'.encode())
        data = b''
        while chunk := sock.recv(65536):
            data += chunk
    head, _, body = data.partition(b'\r\n\r\n')
    status = int(head.split(b' ', 2)[1])
    if b'transfer-encoding: chunked' in head.lower():
        out, rest = b'', body
        while rest:
            size_line, _, rest = rest.partition(b'\r\n')
            size = int(size_line, 16)
            if size == 0:
                break
            out, rest = out + rest[:size], rest[size + 2:]
        body = out
    return status, body


def http_post_json(port: int, path: str, payload: dict, timeout: float = 5.0) -> int:
    body = json.dumps(payload).encode()
    with socket.create_connection(('127.0.0.1', port), timeout=timeout) as sock:
        sock.sendall(f'POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n'
                     f'Content-Length: {len(body)}\r\nConnection: close\r\n\r\n'.encode() + body)
        data = b''
        while chunk := sock.recv(65536):
            data += chunk
    return int(data.split(b' ', 2)[1])


def substitute_listener(port: int) -> socket.socket:
    """A third party taking `port` (bind + listen, no SO_REUSE*). Raises OSError if taken."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        sock.bind(('127.0.0.1', port))
        sock.listen(16)
    except OSError:
        sock.close()
        raise
    return sock


def recorded(path: Path) -> list[dict]:
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def bearer_requests(path: Path) -> list[dict]:
    return [r for r in recorded(path) if any(k == 'authorization' for k, _ in r['headers'])]


def socket_inodes(pid: int | str = 'self') -> set[str]:
    out = set()
    for fd in os.listdir(f'/proc/{pid}/fd'):
        try:
            target = os.readlink(f'/proc/{pid}/fd/{fd}')
        except OSError:
            continue
        if target.startswith('socket:'):
            out.add(target)
    return out
