"""tests/qt: isolation and preconditions (spec rev. 13, REQ16 "Testes obrigatórios nomeados"; C7).

- C7: every test runs with a temporary HOME and XDG_* tree, inside a temporary cwd and without any
  `MAI_*` variable. A guard proves, after each test, that the REAL user locations (config, data,
  cache of `MAI`) were not created or modified; paths resolved by the code under test must stay in
  the temporary tree (`assert_inside`).
- The Python backend (`mai`, `mai.*`; not `mai_qt`) cannot be imported while a test runs.
- A missing Rust binary FAILS the test (never skips)."""
from __future__ import annotations

import importlib.abc
import os
import sys
from dataclasses import dataclass
from pathlib import Path

import pytest
from mb_support import API_BIN, FAILPOINTS_BIN, FAKE_BIN, ROOT

os.environ.setdefault('QT_QPA_PLATFORM', 'offscreen')


def _real_locations() -> list[Path]:
    """Where `mai_qt` would write for the REAL user (captured before any isolation)."""
    home = Path(os.path.expanduser('~'))
    config = Path(os.environ.get('XDG_CONFIG_HOME') or home / '.config')
    data = Path(os.environ.get('XDG_DATA_HOME') or home / '.local/share')
    cache = Path(os.environ.get('XDG_CACHE_HOME') or home / '.cache')
    return [config / 'MAI', config / 'MAI/mai-qt.conf', data / 'MAI', data / 'MAI/mai-qt',
            cache / 'MAI', cache / 'MAI/mai-qt']


REAL_LOCATIONS = _real_locations()


def _snapshot() -> list[tuple[str, int, int] | None]:
    """Metadata only (never content): existence, mtime and size of each real location."""
    out = []
    for p in REAL_LOCATIONS:
        try:
            st = p.lstat()
        except FileNotFoundError:
            out.append(None)
        else:
            out.append((str(p), st.st_mtime_ns, st.st_size))
    return out


REAL_BEFORE = _snapshot()


class _BlockPythonBackend(importlib.abc.MetaPathFinder):
    def find_spec(self, name, path=None, target=None):
        if name == 'mai' or name.startswith('mai.'):
            raise ImportError(f'backend Python bloqueado em tests/qt: {name}')


@pytest.fixture(autouse=True)
def no_python_backend():
    finder = _BlockPythonBackend()
    evicted = {k: sys.modules.pop(k) for k in list(sys.modules) if k == 'mai' or k.startswith('mai.')}
    sys.meta_path.insert(0, finder)
    try:
        yield
    finally:
        sys.meta_path.remove(finder)
        sys.modules.update(evicted)


@dataclass
class Isolated:
    root: Path
    home: Path
    config: Path
    data: Path
    cache: Path
    cwd: Path

    def assert_inside(self, *paths: Path) -> None:
        for p in paths:
            resolved = Path(p).resolve()
            assert resolved.is_relative_to(self.root.resolve()), f'{p} fora do diretório temporário'


@pytest.fixture(autouse=True)
def isolated(tmp_path, monkeypatch) -> Isolated:
    root = tmp_path / 'iso'
    home, config, data, cache, state, runtime, cwd = (root / d for d in (
        'home', 'xdg-config', 'xdg-data', 'xdg-cache', 'xdg-state', 'xdg-runtime', 'cwd'))
    for d in (home, config, data, cache, state, runtime, cwd):
        d.mkdir(parents=True, mode=0o700)
    for key in list(os.environ):
        if key.startswith('MAI_'):
            monkeypatch.delenv(key)
    monkeypatch.setenv('HOME', str(home))
    monkeypatch.setenv('XDG_CONFIG_HOME', str(config))
    monkeypatch.setenv('XDG_DATA_HOME', str(data))
    monkeypatch.setenv('XDG_CACHE_HOME', str(cache))
    monkeypatch.setenv('XDG_STATE_HOME', str(state))
    monkeypatch.setenv('XDG_RUNTIME_DIR', str(runtime))
    monkeypatch.chdir(cwd)
    yield Isolated(root, home, config, data, cache, cwd)
    assert _snapshot() == REAL_BEFORE, 'um teste tocou em configuração, dados ou cache REAIS do MAI'


@pytest.fixture(autouse=True)
def rust_binaries():
    missing = [p for p in (API_BIN, FAILPOINTS_BIN, FAKE_BIN) if not p.is_file()]
    if missing:
        pytest.fail('binário ausente (compile antes do pytest): ' + ', '.join(str(p.relative_to(ROOT)) for p in missing))
