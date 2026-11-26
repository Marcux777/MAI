"""Configuration of the managed Rust backend (spec rev. 13, REQ16 "Configuração do backend
gerenciado" and MB3; Security conditions C9, C10 and C11).

Nothing here reads a `.env` file or imports the Python backend. Paths:

- `<data_dir>`  = `$XDG_DATA_HOME/MAI/mai-qt`   (QStandardPaths AppDataLocation for MAI/mai-qt)
- `<cache_dir>` = `$XDG_CACHE_HOME/MAI/mai-qt`  (CacheLocation)
- settings      = `$XDG_CONFIG_HOME/MAI/mai-qt.conf` (the file of `QSettings("MAI", "mai-qt")`)

They are resolved through the *Generic* locations plus `MAI/mai-qt`, which on Linux are the same
directories, without depending on the global application name.
"""
from __future__ import annotations

import json
import os
import stat
from dataclasses import dataclass, field
from pathlib import Path
from typing import NamedTuple

ORG = 'MAI'
APP = 'mai-qt'

# MB10 categories (local, sanitized messages; never a path, token or stderr) plus C11's two.
BACKEND_BINARY_MISSING = 'BACKEND_BINARY_MISSING'
BACKEND_ENV_FILE_PRESENT = 'BACKEND_ENV_FILE_PRESENT'
BACKEND_START_TIMEOUT = 'BACKEND_START_TIMEOUT'
BACKEND_START_FAILED = 'BACKEND_START_FAILED'
BACKEND_EXITED = 'BACKEND_EXITED'
BACKEND_DB_LOCKED = 'BACKEND_DB_LOCKED'
BACKEND_HEALTH_FAILED = 'BACKEND_HEALTH_FAILED'
BACKEND_DB_CHOICE_REQUIRED = 'BACKEND_DB_CHOICE_REQUIRED'
BACKEND_DB_MISSING = 'BACKEND_DB_MISSING'


class BackendStartError(Exception):
    """A start (or an exit) of the managed backend, reduced to a category and an exit code."""

    def __init__(self, category: str, exit_code: int | None = None) -> None:
        super().__init__(category)
        self.category = category
        self.exit_code = exit_code

    def __str__(self) -> str:
        return self.category if self.exit_code is None else f'{self.category} ({self.exit_code})'


class UnsafeDirectory(Exception):
    """C10: a managed directory is a link, not a directory, or not owned by this user."""


# ------------------------------------------------------------------------------- credentials
CREDENTIAL_KEYS = ('MAI_API_TOKEN', 'MAI_ADMIN_USERNAME', 'MAI_ADMIN_PASSWORD', 'MAI_OPDS_USERNAME',
                   'MAI_OPDS_PASSWORD', 'MAI_GOOGLE_BOOKS_KEY')


@dataclass(frozen=True)
class Credentials:
    """Credentials taken out of the Qt environment at the start of `main()` (memory only)."""

    api_token: str | None = field(default=None, repr=False)
    admin_username: str | None = field(default=None, repr=False)
    admin_password: str | None = field(default=None, repr=False)
    opds_username: str | None = field(default=None, repr=False)
    opds_password: str | None = field(default=None, repr=False)
    google_books_key: str | None = field(default=None, repr=False)


def take_process_credentials(environ=None) -> Credentials:
    """Reads the credential variables into memory and REMOVES them from `environ` (default: the
    process environment), so no helper started by the Qt (file opener, ...) inherits them."""
    env = os.environ if environ is None else environ
    values = {key: env.pop(key, None) for key in CREDENTIAL_KEYS}
    return Credentials(values['MAI_API_TOKEN'], values['MAI_ADMIN_USERNAME'], values['MAI_ADMIN_PASSWORD'],
                       values['MAI_OPDS_USERNAME'], values['MAI_OPDS_PASSWORD'], values['MAI_GOOGLE_BOOKS_KEY'])


# ------------------------------------------------------------------------------------- paths
def _generic(location) -> Path:
    from PySide6.QtCore import QStandardPaths

    value = QStandardPaths.writableLocation(location)
    if not value or not os.path.isabs(value):
        raise UnsafeDirectory('standard location unavailable')
    return Path(value)


@dataclass(frozen=True)
class ManagedPaths:
    data_dir: Path
    cache_dir: Path
    config_file: Path

    @classmethod
    def default(cls) -> ManagedPaths:
        from PySide6.QtCore import QStandardPaths as S

        return cls(data_dir=_generic(S.StandardLocation.GenericDataLocation) / ORG / APP,
                   cache_dir=_generic(S.StandardLocation.GenericCacheLocation) / ORG / APP,
                   config_file=_generic(S.StandardLocation.GenericConfigLocation) / ORG / f'{APP}.conf')

    @property
    def backend_dir(self) -> Path:
        return self.data_dir / 'backend'

    @property
    def logs_dir(self) -> Path:
        return self.data_dir / 'logs'

    @property
    def default_db_path(self) -> Path:
        return self.data_dir / 'data' / 'mai.db'

    @property
    def default_upload_dir(self) -> Path:
        return self.data_dir / 'uploads'

    @property
    def files_cache_dir(self) -> Path:
        return self.cache_dir / 'files'


def ensure_private_dir(path: Path) -> None:
    """C10, at every start: the directory exists, is not a link, belongs to this user and is
    0700 (created that way, tightened if it was loosened). Parents are created 0700 too."""
    path = Path(path)
    try:
        st = os.lstat(path)
    except FileNotFoundError:
        if path.parent != path:
            parent_missing = not os.path.lexists(path.parent)
            if parent_missing:
                ensure_private_dir(path.parent)
        os.mkdir(path, 0o700)
        st = os.lstat(path)
    if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
        raise UnsafeDirectory('not a directory')
    if st.st_uid != os.getuid():
        raise UnsafeDirectory('not owned by this user')
    if stat.S_IMODE(st.st_mode) != 0o700:
        os.chmod(path, 0o700, follow_symlinks=False)


# ---------------------------------------------------------------------------------- settings
PATH_KEYS = ('backend/db_path', 'backend/upload_dir', 'backend/library_dir')
LIST_KEYS = ('backend/watch_paths', 'backend/organizer_roots', 'backend/allowed_source_roots')
BOOL_KEYS = ('backend/disable_watcher', 'backend/pdf_ocr_enabled')
TEXT_KEYS = ('backend/pdf_ocr_lang', 'backend/google_books_key', 'ui/theme')
# C11 bookkeeping (not edited by the user): 'new' (the child creates it) or 'existing'
INTERNAL_KEYS = ('backend/db_mode', 'backend/db_created')
KNOWN_KEYS = PATH_KEYS + LIST_KEYS + BOOL_KEYS + TEXT_KEYS + INTERNAL_KEYS

# Environment seeds (absolute paths only, once). MAI_DB_PATH is only PROPOSED (C11).
SEED_ENV = {'backend/upload_dir': 'MAI_UPLOAD_DIR', 'backend/library_dir': 'MAI_LIBRARY_DIR',
            'backend/watch_paths': 'MAI_WATCH_PATHS', 'backend/organizer_roots': 'MAI_ORGANIZER_ROOTS',
            'backend/allowed_source_roots': 'MAI_ALLOWED_SOURCE_ROOTS'}


def _absolute(value) -> str:
    text = os.fspath(value)
    if not text or not os.path.isabs(text):
        raise ValueError('caminho precisa ser absoluto')
    return os.path.normpath(text)


def _split_env_list(raw: str) -> list[str]:
    raw = raw.strip()
    if raw.startswith('['):
        items = json.loads(raw)
        if not isinstance(items, list) or not all(isinstance(i, str) for i in items):
            raise ValueError('lista inválida')
        return [i.strip() for i in items if i.strip()]
    return [i.strip() for i in raw.replace(':', ',').split(',') if i.strip()]


class DbStatus(NamedTuple):
    kind: str  # 'choice_required' | 'missing' | 'ready'
    path: Path
    exists: bool


@dataclass(frozen=True)
class LaunchPlan:
    """Everything a start needs, validated (directories private, no `.env`, database decided)."""

    cwd: Path
    log_file: Path
    db_path: Path
    upload_dir: Path
    watch_paths: tuple[str, ...]
    library_dir: str
    organizer_roots: tuple[str, ...]
    allowed_source_roots: tuple[str, ...]
    disable_watcher: bool
    pdf_ocr_enabled: bool
    pdf_ocr_lang: str
    google_books_key: str = field(repr=False)


class ManagedConfig:
    """The Qt configuration repository (`QSettings("MAI", "mai-qt")`, an INI file) for the
    managed backend. Every path is absolute; lists are stored as JSON arrays."""

    def __init__(self, paths: ManagedPaths, credentials: Credentials | None = None, environ=None) -> None:
        from PySide6.QtCore import QSettings

        self.paths = paths
        self._credentials = credentials or Credentials()
        self._environ = os.environ if environ is None else environ
        self.notices: list[str] = []
        ensure_private_dir(paths.config_file.parent)
        self._settings = QSettings(str(paths.config_file), QSettings.Format.IniFormat)
        self._seed_from_environment()

    # -- storage -------------------------------------------------------------------------------
    def _raw(self, key: str) -> str | None:
        value = self._settings.value(key)
        return None if value is None else str(value)

    def _write(self, key: str, value: str | None) -> None:
        if value is None:
            self._settings.remove(key)
        else:
            self._settings.setValue(key, value)
        self._settings.sync()
        if self.paths.config_file.exists():
            os.chmod(self.paths.config_file, 0o600, follow_symlinks=False)

    def get(self, key: str):
        if key not in KNOWN_KEYS:
            raise ValueError('chave desconhecida')
        raw = self._raw(key)
        if key in LIST_KEYS:
            return json.loads(raw) if raw else []
        if key in BOOL_KEYS:
            return raw == 'true'
        return raw

    def set(self, key: str, value) -> None:
        """User edit (settings page). Relative paths are refused; unknown keys too (C6)."""
        if key not in KNOWN_KEYS or key in INTERNAL_KEYS or key == 'backend/db_path':
            raise ValueError('chave não editável')
        if key in PATH_KEYS:
            stored = None if value in (None, '') and key == 'backend/library_dir' else _absolute(value)
        elif key in LIST_KEYS:
            stored = json.dumps([_absolute(v) for v in value])
        elif key in BOOL_KEYS:
            stored = 'true' if bool(value) else 'false'
        else:
            stored = None if value in (None, '') else str(value)
        self._write(key, stored)

    def _seed_from_environment(self) -> None:
        for key, var in SEED_ENV.items():
            raw = self._environ.get(var)
            if raw is None or self._raw(key) is not None:
                continue
            try:
                if key in LIST_KEYS:
                    items = _split_env_list(raw)
                    self._write(key, json.dumps([_absolute(i) for i in items]))
                else:
                    self._write(key, _absolute(raw.strip()))
            except ValueError:
                self.notices.append(f'{var} ignorada: caminho relativo ou inválido')
        db_env = self._environ.get('MAI_DB_PATH')
        if db_env is not None and self._raw('backend/db_path') is None and not os.path.isabs(db_env.strip()):
            self.notices.append('MAI_DB_PATH relativo ignorado')

    # -- C11: the database -----------------------------------------------------------------------
    def _proposed_db_path(self) -> Path:
        db_env = (self._environ.get('MAI_DB_PATH') or '').strip()
        return Path(os.path.normpath(db_env)) if os.path.isabs(db_env) else self.paths.default_db_path

    def db_status(self) -> DbStatus:
        configured = self._raw('backend/db_path')
        mode = self._raw('backend/db_mode')
        if configured is None or mode not in ('new', 'existing'):
            path = self._proposed_db_path()
            return DbStatus('choice_required', path, os.path.lexists(path))
        path = Path(configured)
        exists = os.path.lexists(path)
        must_exist = mode == 'existing' or self._raw('backend/db_created') == 'true'
        if must_exist and not exists:
            return DbStatus('missing', path, False)
        if not must_exist and exists:
            return DbStatus('choice_required', path, True)  # something appeared: ask again
        return DbStatus('ready', path, exists)

    def confirm_new_database(self, path) -> None:
        """First run, "novo": the child creates the database at `path` (which must not exist)."""
        target = Path(_absolute(path))
        if os.path.lexists(target):
            raise ValueError('já existe um arquivo nesse caminho; escolha "existente"')
        self._write('backend/db_path', str(target))
        self._write('backend/db_mode', 'new')
        self._write('backend/db_created', 'false')

    def confirm_existing_database(self, path, *, python_app_closed: bool, backup_made: bool) -> None:
        """First run, "existente": only with the user's confirmation that the Python app is closed
        and that a copy of the database was made. The file is never moved or deleted."""
        if not (python_app_closed and backup_made):
            raise ValueError('feche o app Python e faça uma cópia do banco antes')
        target = Path(_absolute(path))
        try:
            st = os.lstat(target)
        except OSError:
            raise ValueError('banco não encontrado') from None
        if not stat.S_ISREG(st.st_mode):
            raise ValueError('o banco precisa ser um arquivo regular')
        self._write('backend/db_path', str(target))
        self._write('backend/db_mode', 'existing')
        self._write('backend/db_created', 'true')

    def mark_database_created(self) -> None:
        """After a successful start: from now on a missing database is an error (C11)."""
        if self._raw('backend/db_mode') == 'new':
            self._write('backend/db_created', 'true')

    # -- start -----------------------------------------------------------------------------------
    def prepare_launch(self) -> LaunchPlan:
        status = self.db_status()
        if status.kind == 'choice_required':
            raise BackendStartError(BACKEND_DB_CHOICE_REQUIRED)
        if status.kind == 'missing':
            raise BackendStartError(BACKEND_DB_MISSING)
        p = self.paths
        upload_dir = Path(self.get('backend/upload_dir') or p.default_upload_dir)
        try:
            for d in (p.data_dir, p.backend_dir, p.logs_dir, p.cache_dir, p.files_cache_dir):
                ensure_private_dir(d)
            for d in (status.path.parent, upload_dir):
                if d.is_relative_to(p.data_dir):
                    ensure_private_dir(d)
        except (UnsafeDirectory, OSError):
            raise BackendStartError(BACKEND_START_FAILED) from None
        if os.path.lexists(p.backend_dir / '.env'):  # C9: also a (broken) link
            raise BackendStartError(BACKEND_ENV_FILE_PRESENT)
        env_key = self._credentials.google_books_key
        return LaunchPlan(
            cwd=p.backend_dir, log_file=p.logs_dir / 'backend.log', db_path=status.path, upload_dir=upload_dir,
            watch_paths=tuple(self.get('backend/watch_paths')), library_dir=self.get('backend/library_dir') or '',
            organizer_roots=tuple(self.get('backend/organizer_roots')),
            allowed_source_roots=tuple(self.get('backend/allowed_source_roots')),
            disable_watcher=self.get('backend/disable_watcher'), pdf_ocr_enabled=self.get('backend/pdf_ocr_enabled'),
            pdf_ocr_lang=self.get('backend/pdf_ocr_lang') or 'eng',
            google_books_key=env_key or self.get('backend/google_books_key') or '')


# ------------------------------------------------------------------------- the child's env
CHILD_ENV_PASSTHROUGH = ('PATH', 'HOME', 'LANG', 'LC_ALL', 'LC_CTYPE', 'TZ', 'TMPDIR', 'TESSDATA_PREFIX')
CHILD_ENV_EXPLICIT = (
    'MAI_API_TOKEN', 'MAI_REQUIRE_AUTH_LOOPBACK', 'MAI_MANAGED_PARENT_PID', 'MAI_BEHIND_TLS_PROXY',
    'MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP', 'MAI_EXPOSE_FULL_PATHS', 'MAI_ALLOW_UNRESTRICTED_DELETE_DISK',
    'MAI_ADMIN_PASSWORD', 'MAI_OPDS_USERNAME', 'MAI_OPDS_PASSWORD', 'MAI_CORS_ORIGINS', 'MAI_ALLOWED_HOSTS',
    'MAI_DB_PATH', 'MAI_UPLOAD_DIR', 'MAI_WATCH_PATHS', 'MAI_LIBRARY_DIR', 'MAI_ORGANIZER_ROOTS',
    'MAI_ALLOWED_SOURCE_ROOTS', 'MAI_DISABLE_WATCHER', 'MAI_PDF_OCR_ENABLED', 'MAI_PDF_OCR_LANG',
    'MAI_GOOGLE_BOOKS_KEY')
TEST_ENV_PREFIXES = ('MAI_FAKE_', 'MAI_TEST_')


def _json_list(items) -> str:
    return json.dumps(list(items)) if items else ''


def build_child_env(plan: LaunchPlan, *, token: str, parent_pid: int, environ=None,
                    test_env: dict[str, str] | None = None) -> dict[str, str]:
    """MB3: built from scratch. A closed passthrough list, then EXPLICIT values (empty ones too):
    `dotenvy` only fills absent variables, so a hostile `.env` cannot change any of them."""
    src = os.environ if environ is None else environ
    env = {k: src[k] for k in CHILD_ENV_PASSTHROUGH if k in src}
    env.update({
        'MAI_API_TOKEN': token, 'MAI_REQUIRE_AUTH_LOOPBACK': '1', 'MAI_MANAGED_PARENT_PID': str(parent_pid),
        'MAI_BEHIND_TLS_PROXY': '0', 'MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP': '0', 'MAI_EXPOSE_FULL_PATHS': '0',
        'MAI_ALLOW_UNRESTRICTED_DELETE_DISK': '0', 'MAI_ADMIN_PASSWORD': '', 'MAI_OPDS_USERNAME': '',
        'MAI_OPDS_PASSWORD': '', 'MAI_CORS_ORIGINS': '', 'MAI_ALLOWED_HOSTS': '',
        'MAI_DB_PATH': str(plan.db_path), 'MAI_UPLOAD_DIR': str(plan.upload_dir),
        'MAI_WATCH_PATHS': _json_list(plan.watch_paths), 'MAI_LIBRARY_DIR': plan.library_dir,
        'MAI_ORGANIZER_ROOTS': _json_list(plan.organizer_roots),
        'MAI_ALLOWED_SOURCE_ROOTS': _json_list(plan.allowed_source_roots),
        'MAI_DISABLE_WATCHER': '1' if plan.disable_watcher else '0',
        'MAI_PDF_OCR_ENABLED': '1' if plan.pdf_ocr_enabled else '0', 'MAI_PDF_OCR_LANG': plan.pdf_ocr_lang,
        'MAI_GOOGLE_BOOKS_KEY': plan.google_books_key,
    })
    for key, value in (test_env or {}).items():
        if not key.startswith(TEST_ENV_PREFIXES):
            raise ValueError('test_env aceita só MAI_FAKE_* e MAI_TEST_*')
        env[key] = value
    return env
