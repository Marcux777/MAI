#!/usr/bin/env bash
# G0 (matriz rust-migration-closure.md §2): records and compares METADATA of the real databases.
# It NEVER opens them: only `stat` and `readlink` (dev, inode, size, mtime, ctime, type and the real
# path). A symbolic link is recorded twice: the link (and where it points) and its TARGET, so a change
# in the target is seen too. Absent files are recorded too.
#   scripts/guard-real-dbs.sh before   # before G1
#   scripts/guard-real-dbs.sh after    # after the last gate: exit 0 only if identical
# Watched: $HOME/.mai/data/mai.db, <canonical repository>/var/data/mai.db and the database of the
# installed desktop (${XDG_DATA_HOME:-$HOME/.local/share}/MAI/data/mai.db, plus the `db_path` of
# desktop.toml when it names another file), each with -wal, -shm and -journal. The canonical repository is MAI_GUARD_REPO (absolute folder) when set; otherwise this
# checkout when it is a standalone repository, or the main working tree when it is a linked worktree.
# From a CLONE (alternates, or an `origin` that is a local path) the canonical repository cannot be
# known: exit 2 unless MAI_GUARD_REPO is set (it would otherwise watch only the clone's own database).
set -u
mode=${1:-}
case "$mode" in
  before|after) ;;
  *) echo "usage: $0 before|after"; exit 2 ;;
esac
here=$(cd "$(dirname "$0")/.." && pwd)
state="${MAI_GUARD_STATE:-$here/tmp/rust-migration/guard-real-dbs.state}"
fail() { echo "$1"; echo "RESULT G0-$mode exit=2"; exit 2; }

# Prints the canonical repository; on failure prints the reason and exits 2 (in its subshell).
canonical() {
  if [ -n "${MAI_GUARD_REPO:-}" ]; then
    case "$MAI_GUARD_REPO" in
      /*) ;;
      *) echo "MAI_GUARD_REPO must be absolute: $MAI_GUARD_REPO"; exit 2 ;;
    esac
    [ -d "$MAI_GUARD_REPO" ] || { echo "MAI_GUARD_REPO is not a folder: $MAI_GUARD_REPO"; exit 2; }
    (cd "$MAI_GUARD_REPO" && pwd)
    return
  fi
  command -v git >/dev/null 2>&1 || { echo "git missing: canonical repository unknown; set MAI_GUARD_REPO"; exit 2; }
  local common main url
  common=$(git -C "$here" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) ||
    { echo "not a git checkout ($here): set MAI_GUARD_REPO"; exit 2; }
  [ "$(basename "$common")" = .git ] || { echo "unknown repository layout ($common): set MAI_GUARD_REPO"; exit 2; }
  main=$(dirname "$common")
  if [ -s "$common/objects/info/alternates" ]; then
    echo "clone with alternates ($main): set MAI_GUARD_REPO to the canonical repository"; exit 2
  fi
  url=$(git -C "$main" config --get remote.origin.url 2>/dev/null || true)
  case "$url" in
    '') ;;
    file://*|/*|./*|../*|'~'*) echo "clone of a local repository ($main, origin $url): set MAI_GUARD_REPO"; exit 2 ;;
    *://*|*@*:*) ;;
    *) if [ -e "$url" ] || [ -e "$main/$url" ]; then
         echo "clone of a local repository ($main, origin $url): set MAI_GUARD_REPO"; exit 2
       fi ;;
  esac
  printf '%s\n' "$main"
}
repo=$(canonical) || fail "$repo"

# One file, never opened: `stat` (lstat for the link, stat -L for its target) and `readlink`.
entry() {
  local f=$1 meta='%d %i %s %Y %y %Z %F'
  if [ -L "$f" ]; then
    printf '%s link %s -> %s\n' "$f" "$(stat -c "$meta" -- "$f")" "$(readlink -- "$f")"
    if [ -e "$f" ]; then
      printf '%s target %s %s\n' "$f" "$(readlink -f -- "$f")" "$(stat -L -c "$meta" -- "$f")"
    else
      printf '%s target absent %s\n' "$f" "$(readlink -m -- "$f")"
    fi
  elif [ -e "$f" ]; then
    printf '%s %s real %s\n' "$f" "$(stat -c "$meta" -- "$f")" "$(readlink -f -- "$f")"
  else
    printf '%s absent\n' "$f"
  fi
}
# The database the installed desktop uses: the default one and, when `desktop.toml` names another,
# that one too. Only the `db_path` line of the configuration is read (a path, not a secret).
desktop_dbs() {
  local default="${XDG_DATA_HOME:-$HOME/.local/share}/MAI/data/mai.db"
  local config="${XDG_CONFIG_HOME:-$HOME/.config}/MAI/desktop.toml" chosen=
  printf '%s\n' "$default"
  if [ -f "$config" ]; then
    chosen=$(sed -n 's/^[[:space:]]*db_path[[:space:]]*=[[:space:]]*"\(\/[^"]*\)"[[:space:]]*$/\1/p' "$config" | head -n 1)
    if [ -n "$chosen" ] && [ "$chosen" != "$default" ]; then
      printf '%s\n' "$chosen"
    fi
  fi
}
list() {
  printf 'repo %s\n' "$repo"
  {
    printf '%s\n' "$HOME/.mai/data/mai.db" "$repo/var/data/mai.db"
    desktop_dbs
  } | awk '!seen[$0]++' | while IFS= read -r db; do
    for f in "$db" "$db-wal" "$db-shm" "$db-journal"; do
      entry "$f"
    done
  done
}
case "$mode" in
  before)
    mkdir -p "$(dirname "$state")"
    list > "$state"
    cat "$state"
    echo "RESULT G0-before exit=0"
    ;;
  after)
    [ -f "$state" ] || { echo "no 'before' state: $state"; echo "RESULT G0-after exit=2"; exit 2; }
    if diff -u "$state" <(list); then
      echo "RESULT G0-after exit=0"
    else
      echo "real databases CHANGED"
      echo "RESULT G0-after exit=1"
      exit 1
    fi
    ;;
esac
