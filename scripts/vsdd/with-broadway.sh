#!/usr/bin/env bash
# Roda um comando contra um servidor gráfico sem tela (gtk4-broadwayd), com HOME, XDG_* e
# XDG_RUNTIME_DIR temporários. Nunca usa a sessão, a pasta pessoal nem o barramento do usuário.
# Uso: with-broadway.sh <pasta-base> <comando...>
# Saída: a do comando; 3 (BLOCKED) sem gtk4-broadwayd ou se o servidor não subir.
set -uo pipefail
[[ $# -ge 2 ]] || { echo "uso: $0 <pasta-base> <comando...>" >&2; exit 3; }
base=$1
shift
server=$(command -v gtk4-broadwayd) || { echo "BLOCKED: gtk4-broadwayd ausente" >&2; exit 3; }
dir=$(mktemp -d "$base/b.XXXXXX") || exit 3
broadway=""
cleanup() {
  [[ -z $broadway ]] || { kill "$broadway" 2>/dev/null; wait "$broadway" 2>/dev/null; }
  rm -rf -- "$dir"
}
trap cleanup EXIT
mkdir -m 700 "$dir/h" "$dir/r" "$dir/cfg" "$dir/data" "$dir/cache" "$dir/state" || exit 3
# Mantém a toolchain visível depois de trocar o HOME.
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$dir/h" XDG_RUNTIME_DIR="$dir/r" XDG_CONFIG_HOME="$dir/cfg" XDG_DATA_HOME="$dir/data" \
  XDG_CACHE_HOME="$dir/cache" XDG_STATE_HOME="$dir/state"
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS MAI_DB_PATH MAI_GOOGLE_BOOKS_KEY
display=$((20 + $$ % 400))
# Sem `-u` o gtk4-broadwayd serve a tela por HTTP, sem senha, em TODAS as interfaces de rede (GTK 4.22):
# quem alcançasse a porta controlaria o app. Com um soquete local na pasta privada, nenhuma porta é aberta.
"$server" -u "$XDG_RUNTIME_DIR/http.sock" ":$display" >"$dir/broadwayd.log" 2>&1 &
broadway=$!
socket="$XDG_RUNTIME_DIR/broadway$((display + 1)).socket"
for _ in $(seq 1 100); do
  [[ -S $socket ]] && break
  kill -0 "$broadway" 2>/dev/null || break
  sleep 0.1
done
if [[ ! -S $socket ]]; then
  echo "BLOCKED: gtk4-broadwayd não subiu" >&2
  cat "$dir/broadwayd.log" >&2
  exit 3
fi
# GSK em software e sem barramento: o teste não depende de GPU nem da sessão.
GDK_BACKEND=broadway BROADWAY_DISPLAY=":$display" GSK_RENDERER=cairo GTK_A11Y=none NO_AT_BRIDGE=1 \
  GIO_USE_VFS=local GSETTINGS_BACKEND=memory GDK_DEBUG=no-portals "$@"
