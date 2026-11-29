#!/usr/bin/env bash
# Recusa (exit 3) árvore montada com banco, .env, segredo ou chave. Só olha nomes; não abre arquivo.
set -euo pipefail
found=$(find /work \( -iname '*.db*' -o -iname '*.sqlite*' -o \( -name '.env*' ! -name '.env.example' \) \
  -o -iname '*.pem' -o -iname '*.key' -o -name 'id_*' \) -print) \
  || { echo "BLOCKED: não foi possível varrer /work" >&2; exit 3; }
if [[ -n $found ]]; then
  printf 'BLOCKED: a árvore montada tem arquivo proibido (banco, .env ou chave):\n%s\n' "$found" >&2
  exit 3
fi
exec "$@"
