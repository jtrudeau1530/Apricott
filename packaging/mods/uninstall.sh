#!/usr/bin/env bash
# Removes Apricott's own mods (the apricott.* folders in
# ~/.local/share/apricott/mods). Mods you added yourself stay.
#
#   ./uninstall.sh
#
# Racks that use these mods keep their modules; Apricott shows them as
# missing until the mods are installed again.
set -euo pipefail

main() {
  local a
  for a in "$@"; do
    case "$a" in
      -h|--help) awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
      *) die "unknown option '$a' (see --help)" ;;
    esac
  done
  [[ $EUID -ne 0 ]] || die "run this as your normal user, not as root."
  [[ -n "${HOME:-}" && -d "$HOME" ]] || die "HOME is not set."

  local mods="${XDG_DATA_HOME:-$HOME/.local/share}/apricott/mods" m n=0
  # a linked folder loses only its link, never what it points to
  for m in "$mods"/apricott.*; do
    if [[ -L "$m" ]]; then
      rm -f -- "$m"; n=$((n + 1))
    elif [[ -d "$m" && -f "$m/mod.toml" ]]; then
      rm -rf -- "$m"; n=$((n + 1))
    fi
  done
  # left by an install that was cut short
  for m in "$mods"/.apricott.*.new; do
    if [[ -L "$m" ]]; then rm -f -- "$m"; elif [[ -d "$m" ]]; then rm -rf -- "$m"; fi
  done
  rmdir -- "$mods" 2>/dev/null || true

  [[ $n -gt 0 ]] || { say "No Apricott mods in $mods"; exit 0; }
  say "Removed Apricott's mods ($n) from $mods"
  printf '\nRestart Apricott to drop them:\n  systemctl --user restart apricott\n'
}

say()  { printf '==> %s\n' "$*"; }
die()  { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

main "$@"
exit
