#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

BUILD_VENV="${MAI_BUILD_VENV:-$REPO_ROOT/.venv-build}"
PYTHON_VERSION="${MAI_BUILD_PYTHON:-3.12}"

if ! command -v uv >/dev/null 2>&1; then
  echo "Erro: 'uv' não encontrado no PATH." >&2
  exit 1
fi

if [ ! -d "$BUILD_VENV" ]; then
  uv venv "$BUILD_VENV" --python "$PYTHON_VERSION"
fi

uv pip install --python "$BUILD_VENV/bin/python" -q -e . pyinstaller

"$BUILD_VENV/bin/pyinstaller" --noconfirm --clean "$REPO_ROOT/packaging/mai.spec"

if [ ! -x "$REPO_ROOT/dist/mai-qt/mai-qt" ]; then
  echo "Erro: executável esperado não encontrado em dist/mai-qt/mai-qt" >&2
  exit 1
fi

echo "Build concluído: $REPO_ROOT/dist/mai-qt/mai-qt"
