#!/usr/bin/env bash
# Installs Apricott's own mods (per user, no root needed).
#
#   ./install.sh    install or update the mods
#
# Copies the apricott.* folders in mods/ to ~/.local/share/apricott/mods,
# where Apricott loads mods from. Only those folders are replaced; mods you
# added yourself stay. Restart Apricott afterwards to load them.
# Remove them again with ./uninstall.sh
set -euo pipefail

main() {
  local a
  for a in "$@"; do
    case "$a" in
      -h|--help) awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
      *) die "unknown option '$a' (see --help)" ;;
    esac
  done

  [[ $EUID -ne 0 ]] || die "run this as your normal user, not as root (it installs for one user)."
  [[ -n "${HOME:-}" && -d "$HOME" ]] || die "HOME is not set."

  local src
  src="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
  [[ -d "$src/mods" ]] || die "this script must stay inside the Apricott mods folder (mods/ not found next to it)."

  local mods="${XDG_DATA_HOME:-$HOME/.local/share}/apricott/mods" m id n=0 ver
  ver="$(cat "$src/VERSION" 2>/dev/null)" || ver=
  say "Installing Apricott's mods${ver:+ $ver} into $mods"
  mkdir -p -- "$mods"
  for m in "$src"/mods/apricott.*; do
    [[ -d "$m" && ! -L "$m" && -f "$m/mod.toml" ]] || continue
    id="$(basename "$m")"
    # a linked folder (a developer's checkout) is left as it is
    if [[ -L "$mods/$id" ]]; then
      say "Leaving $mods/$id as it is (a link)"
      continue
    fi
    rm -rf -- "$mods/.$id.new"
    cp -a -- "$m" "$mods/.$id.new"
    # the source may be read-only (a mounted image, a packaged copy)
    chmod -R u+w -- "$mods/.$id.new"
    rm -rf -- "${mods:?}/$id"
    mv -- "$mods/.$id.new" "$mods/$id"
    n=$((n + 1))
  done
  [[ $n -gt 0 ]] || die "no mods found in $src/mods."

  cat <<EOF

$n mods installed in $mods

Restart Apricott to load them:
  systemctl --user restart apricott
then reopen the rack window. They're in the catalog under their category.
EOF
}

say()  { printf '==> %s\n' "$*"; }
die()  { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

main "$@"
exit
