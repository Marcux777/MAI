"""Managed backend configuration (spec rev. 13 REQ16 "Configuração do backend gerenciado", MB3) plus
the Security conditions C7 (isolation), C9 (`.env` as a broken link), C10 (private directories,
settings 0600, key from the environment never written) and C11 (first run: new or existing
database, never created silently)."""
from __future__ import annotations

import json
import os
import stat

import pytest

from mai_qt import managed_config as mc

SENTINEL_KEY = 'sentinel-google-key-61c2'


def _mode(path) -> int:
    return stat.S_IMODE(os.lstat(path).st_mode)


def _config(**kw) -> mc.ManagedConfig:
    return mc.ManagedConfig(mc.ManagedPaths.default(), **kw)


def _ready(**kw) -> mc.ManagedConfig:
    cfg = _config(**kw)
    cfg.confirm_new_database(cfg.db_status().path)
    return cfg


def test_c7_every_managed_path_resolves_inside_the_temporary_tree(isolated):
    paths = mc.ManagedPaths.default()
    assert paths.data_dir == isolated.data / 'MAI/mai-qt'
    assert paths.cache_dir == isolated.cache / 'MAI/mai-qt'
    assert paths.config_file == isolated.config / 'MAI/mai-qt.conf'
    isolated.assert_inside(paths.data_dir, paths.cache_dir, paths.config_file, paths.backend_dir,
                           paths.logs_dir, paths.default_db_path, paths.default_upload_dir,
                           paths.files_cache_dir)
    plan = _ready().prepare_launch()
    isolated.assert_inside(plan.cwd, plan.db_path, plan.upload_dir, plan.log_file)


def test_c10_directories_are_private_and_rechecked_every_start(isolated):
    paths = mc.ManagedPaths.default()
    paths.data_dir.mkdir(parents=True, mode=0o755)
    os.chmod(paths.data_dir, 0o755)
    cfg = _ready()
    cfg.prepare_launch()
    for d in (paths.data_dir, paths.backend_dir, paths.logs_dir, paths.data_dir / 'data',
              paths.default_upload_dir, paths.cache_dir, paths.files_cache_dir):
        assert _mode(d) == 0o700, d
    # loosened later: the next start tightens it again
    os.chmod(paths.logs_dir, 0o755)
    cfg.prepare_launch()
    assert _mode(paths.logs_dir) == 0o700


@pytest.mark.parametrize('which', ['data_dir', 'backend_dir', 'logs_dir'])
def test_c10_a_symlinked_directory_is_refused_and_its_target_untouched(isolated, which):
    paths = mc.ManagedPaths.default()
    cfg = _ready()
    cfg.prepare_launch()
    victim = isolated.root / 'victim'
    victim.mkdir(mode=0o755)
    os.chmod(victim, 0o755)
    link = getattr(paths, which)
    if which == 'data_dir':
        # replace the whole data dir by a link
        os.rename(link, isolated.root / 'old-data')
    else:
        os.rmdir(link)
    link.symlink_to(victim)
    with pytest.raises(mc.BackendStartError) as err:
        cfg.prepare_launch()
    assert err.value.category == 'BACKEND_START_FAILED'
    assert _mode(victim) == 0o755 and list(victim.iterdir()) == []


def test_c10_a_directory_owned_by_someone_else_is_refused(isolated, monkeypatch):
    cfg = _ready()
    cfg.prepare_launch()
    real_uid = os.getuid()
    monkeypatch.setattr(mc.os, 'getuid', lambda: real_uid + 1)
    with pytest.raises(mc.BackendStartError) as err:
        cfg.prepare_launch()
    assert err.value.category == 'BACKEND_START_FAILED'


def test_c10_settings_file_is_0600_and_a_key_from_the_environment_is_never_written(isolated):
    creds = mc.take_process_credentials({'MAI_GOOGLE_BOOKS_KEY': SENTINEL_KEY})
    cfg = _ready(credentials=creds)
    plan = cfg.prepare_launch()
    assert plan.google_books_key == SENTINEL_KEY
    conf = mc.ManagedPaths.default().config_file
    assert SENTINEL_KEY not in conf.read_text()
    assert _mode(conf) == 0o600 and _mode(conf.parent) == 0o700
    # a key the user typed in the settings page is stored (0600) and used when no env key exists
    cfg2 = _ready()
    cfg2.set('backend/google_books_key', 'typed-key')
    assert _mode(conf) == 0o600
    assert cfg2.prepare_launch().google_books_key == 'typed-key'


def test_credentials_are_taken_out_of_the_qt_environment():
    env = {'MAI_API_TOKEN': 't0k', 'MAI_ADMIN_USERNAME': 'u', 'MAI_ADMIN_PASSWORD': 'p',
           'MAI_OPDS_USERNAME': 'ou', 'MAI_OPDS_PASSWORD': 'op', 'MAI_GOOGLE_BOOKS_KEY': 'g', 'KEEP': '1'}
    creds = mc.take_process_credentials(env)
    assert env == {'KEEP': '1'}
    assert creds.google_books_key == 'g' and creds.admin_password == 'p'
    for secret in ('t0k', "'p'", 'op', "'g'"):
        assert secret not in repr(creds)


def test_mb_absolute_db_and_upload_paths(isolated, monkeypatch):
    """MB3: `MAI_DB_PATH`/`MAI_UPLOAD_DIR` given to the child are absolute; a relative value is
    refused on edit, and a relative environment value is ignored with a notice (C11)."""
    cfg = _ready()
    for key in ('backend/db_path', 'backend/upload_dir', 'backend/library_dir'):
        with pytest.raises(ValueError):
            cfg.set(key, 'relative/dir')
    with pytest.raises(ValueError):
        cfg.set('backend/watch_paths', ['/abs', 'rel'])
    plan = cfg.prepare_launch()
    env = mc.build_child_env(plan, token='0' * 64, parent_pid=os.getpid(), environ={})
    assert os.path.isabs(env['MAI_DB_PATH']) and os.path.isabs(env['MAI_UPLOAD_DIR'])

    # environment seeds: absolute seeds the key ONCE; relative is ignored with a notice
    seeded = isolated.root / 'seeded-uploads'
    monkeypatch.setenv('MAI_UPLOAD_DIR', str(seeded))
    monkeypatch.setenv('MAI_DB_PATH', 'var/data/mai.db')
    paths = mc.ManagedPaths.default()
    paths.config_file.unlink()
    cfg2 = _config()
    assert any('MAI_DB_PATH' in n for n in cfg2.notices), cfg2.notices
    assert cfg2.db_status().path == paths.default_db_path
    assert cfg2.get('backend/upload_dir') == str(seeded)
    monkeypatch.setenv('MAI_UPLOAD_DIR', str(isolated.root / 'other'))
    assert _config().get('backend/upload_dir') == str(seeded)


def test_child_env_is_a_closed_list_with_explicit_neutralizing_values(isolated):
    cfg = _ready()
    plan = cfg.prepare_launch()
    host_env = {'PATH': '/usr/bin', 'HOME': '/h', 'LANG': 'C.UTF-8', 'TZ': 'UTC', 'SECRET_SENTINEL': 'x',
                'HTTP_PROXY': 'http://p', 'PYTHONPATH': '/x', 'LD_PRELOAD': '/evil.so',
                'MAI_BEHIND_TLS_PROXY': '1', 'MAI_DB_PATH': '/elsewhere.db', 'MAI_ADMIN_PASSWORD': 'strong'}
    env = mc.build_child_env(plan, token='a' * 64, parent_pid=4242, environ=host_env)
    allowed = set(mc.CHILD_ENV_PASSTHROUGH) | set(mc.CHILD_ENV_EXPLICIT)
    assert set(env) <= allowed, set(env) - allowed
    assert {k: env[k] for k in ('PATH', 'HOME', 'LANG', 'TZ')} == {'PATH': '/usr/bin', 'HOME': '/h',
                                                                  'LANG': 'C.UTF-8', 'TZ': 'UTC'}
    expected = {'MAI_API_TOKEN': 'a' * 64, 'MAI_REQUIRE_AUTH_LOOPBACK': '1', 'MAI_MANAGED_PARENT_PID': '4242',
                'MAI_BEHIND_TLS_PROXY': '0', 'MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP': '0',
                'MAI_EXPOSE_FULL_PATHS': '0', 'MAI_ALLOW_UNRESTRICTED_DELETE_DISK': '0',
                'MAI_ADMIN_PASSWORD': '', 'MAI_OPDS_USERNAME': '', 'MAI_OPDS_PASSWORD': '',
                'MAI_CORS_ORIGINS': '', 'MAI_ALLOWED_HOSTS': '', 'MAI_DB_PATH': str(plan.db_path),
                'MAI_UPLOAD_DIR': str(plan.upload_dir), 'MAI_WATCH_PATHS': '', 'MAI_LIBRARY_DIR': '',
                'MAI_ORGANIZER_ROOTS': '', 'MAI_ALLOWED_SOURCE_ROOTS': '', 'MAI_DISABLE_WATCHER': '0',
                'MAI_PDF_OCR_ENABLED': '0', 'MAI_PDF_OCR_LANG': 'eng', 'MAI_GOOGLE_BOOKS_KEY': ''}
    assert {k: env[k] for k in expected} == expected
    # lists go as JSON arrays (a path may contain ':' or ',')
    cfg.set('backend/watch_paths', ['/a:b', '/c,d'])
    env = mc.build_child_env(cfg.prepare_launch(), token='a' * 64, parent_pid=1, environ={})
    assert json.loads(env['MAI_WATCH_PATHS']) == ['/a:b', '/c,d']


def test_c9_dotenv_in_backend_dir_is_detected_even_as_a_broken_link(isolated):
    cfg = _ready()
    cfg.prepare_launch()
    dotenv = mc.ManagedPaths.default().backend_dir / '.env'
    dotenv.symlink_to(isolated.root / 'does-not-exist')
    with pytest.raises(mc.BackendStartError) as err:
        cfg.prepare_launch()
    assert err.value.category == 'BACKEND_ENV_FILE_PRESENT'
    assert dotenv.is_symlink(), 'o .env do usuário não é apagado'


def test_c11_first_run_asks_new_or_existing_and_never_creates_silently(isolated, monkeypatch):
    paths = mc.ManagedPaths.default()
    cfg = _config()
    status = cfg.db_status()
    assert (status.kind, status.path, status.exists) == ('choice_required', paths.default_db_path, False)
    with pytest.raises(mc.BackendStartError) as err:
        cfg.prepare_launch()
    assert err.value.category == 'BACKEND_DB_CHOICE_REQUIRED'
    assert not paths.default_db_path.exists()
    # an existing database is only adopted with both acknowledgements (Python app closed, copy made)
    old = isolated.root / 'legacy' / 'mai.db'
    old.parent.mkdir()
    old.write_bytes(b'SQLite format 3\x00legacy')
    for acks in ({'python_app_closed': False, 'backup_made': True}, {'python_app_closed': True, 'backup_made': False}):
        with pytest.raises(ValueError):
            cfg.confirm_existing_database(old, **acks)
    with pytest.raises(ValueError):
        cfg.confirm_existing_database(isolated.root / 'missing.db', python_app_closed=True, backup_made=True)
    with pytest.raises(ValueError):
        cfg.confirm_new_database(old)  # "new" never points at an existing file
    with pytest.raises(ValueError):
        cfg.confirm_new_database('relative.db')
    cfg.confirm_existing_database(old, python_app_closed=True, backup_made=True)
    assert cfg.db_status().kind == 'ready'
    assert cfg.prepare_launch().db_path == old
    # the configured database disappears: an error, never a new empty database
    moved = old.with_name('moved.db')
    os.rename(old, moved)
    assert _config().db_status().kind == 'missing'
    with pytest.raises(mc.BackendStartError) as err:
        _config().prepare_launch()
    assert err.value.category == 'BACKEND_DB_MISSING'
    assert moved.read_bytes() == b'SQLite format 3\x00legacy' and not old.exists()


def test_c11_an_environment_database_is_only_proposed(isolated, monkeypatch):
    existing = isolated.root / 'env.db'
    existing.write_bytes(b'x')
    monkeypatch.setenv('MAI_DB_PATH', str(existing))
    status = _config().db_status()
    assert (status.kind, status.path, status.exists) == ('choice_required', existing, True)


def test_c11_new_database_is_created_by_the_child_only_once(isolated):
    cfg = _ready()
    path = cfg.db_status().path
    assert cfg.db_status().kind == 'ready'
    cfg.prepare_launch()  # allowed: the child will create it
    path.write_bytes(b'created by mai-api')
    cfg.mark_database_created()
    path.unlink()
    with pytest.raises(mc.BackendStartError) as err:
        _config().prepare_launch()
    assert err.value.category == 'BACKEND_DB_MISSING'
