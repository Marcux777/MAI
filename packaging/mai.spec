# -*- mode: python ; coding: utf-8 -*-
from __future__ import annotations

import importlib.util
from pathlib import Path

from PyInstaller.utils.hooks import collect_data_files, collect_submodules

REPO_ROOT = Path(SPECPATH).resolve().parent
WORK_DIR = Path(workpath)
WORK_DIR.mkdir(parents=True, exist_ok=True)

# Wrapper entrypoint para evitar erro de relative import em src/mai_qt/app.py
entrypoint = WORK_DIR / "mai_qt_entry.py"
entrypoint.write_text(
    "from mai_qt.app import main\n\nif __name__ == '__main__':\n    main()\n",
    encoding="utf-8",
)

datas: list[tuple[str, str]] = [
    (str(REPO_ROOT / "db" / "schema.sql"), "db"),
    (str(REPO_ROOT / "packaging" / "mai.svg"), "packaging"),
]

if importlib.util.find_spec("qt_material") is not None:
    datas.extend(collect_data_files("qt_material"))

hiddenimports: list[str] = [
    "mai.main",
    "fastapi",
    "sqlalchemy",
    "sqlalchemy.sql.default_comparator",
    "sqlite3",
    "ebooklib",
    "ebooklib.epub",
    "fitz",
    "pymupdf",
    "PIL",
    "PIL.Image",
    "rapidfuzz",
    "pydantic_settings",
    "watchdog",
    "watchdog.observers",
    "watchdog.events",
    "multipart",
    "python_multipart",
    "PySide6.QtPdf",
    "PySide6.QtPdfWidgets",
    "qt_material",
]
hiddenimports.extend(collect_submodules("uvicorn"))
hiddenimports.extend(collect_submodules("mai.api.routes"))

a = Analysis(
    [str(entrypoint)],
    pathex=[str(REPO_ROOT / "src")],
    binaries=[],
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[],
    noarchive=False,
)

pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name="mai-qt",
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=True,
    disable_windowed_traceback=False,
)

coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    name="mai-qt",
)
