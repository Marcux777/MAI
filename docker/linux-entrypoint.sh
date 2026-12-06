#!/usr/bin/env bash
# Recusa (exit 3) árvore montada com banco, .env, segredo ou chave. Só olha nomes; não abre arquivo.
# MAI_SCAN_ROOT troca a pasta varrida: o scripts/docker-dev usa isso no host, antes de subir o contêiner.
set -euo pipefail
scan_root="${MAI_SCAN_ROOT:-/work}"
found=$(find "$scan_root" \( -iname '*.db*' -o -iname '*.sqlite*' -o \( -name '.env*' ! -name '.env.example' \) \
  -o -iname '*.pem' -o -iname '*.key' -o -name 'id_*' \) -print) \
  || { echo "BLOCKED: não foi possível varrer $scan_root" >&2; exit 3; }
if [[ -n $found ]]; then
  printf 'BLOCKED: a árvore montada tem arquivo proibido (banco, .env ou chave):\n%s\n' "$found" >&2
  exit 3
fi
exec "$@"
