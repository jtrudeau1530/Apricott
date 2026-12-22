#!/usr/bin/env bash
# Apricott installer (per user, no root needed except for the optional
# Stream Deck udev rule).
#
#   ./install.sh            install or update, then start Apricott
#   ./install.sh --no-start install or update, but do not start the service
#   ./install.sh --udev     also install the Stream Deck udev rule (sudo)
#   ./install.sh --no-udev  never ask about the udev rule
#   ./install.sh --force    install even if PipeWire/WirePlumber look too old
#
# What it does:
#   - copies this package to ~/.local/opt/apricott (replacing an older copy)
#   - installs the WirePlumber hand-over hook
#   - installs the systemd user service apricott.service
#   - installs the app icon and the "Apricott" menu entry
#   - restarts WirePlumber and starts Apricott
# Undo everything with ~/.local/opt/apricott/uninstall.sh
set -euo pipefail

# Oldest versions Apricott works with.
PIPEWIRE_MIN=1.4.2
WIREPLUMBER_MIN=0.5.0

FORCE=0

main() {
  local start=1 udev=ask
  local a
  for a in "$@"; do
    case "$a" in
      --no-start) start=0 ;;
      --udev) udev=yes ;;
      --no-udev) udev=no ;;
      --force) FORCE=1 ;;
      -h|--help) awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
      *) die "unknown option '$a' (see --help)" ;;
    esac
  done

  [[ $EUID -ne 0 ]] || die "run this as your normal user, not as root (it installs for one user)."
  [[ -n "${HOME:-}" && -d "$HOME" ]] || die "HOME is not set."

  local src
  src="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
  [[ -x "$src/bin/apricott-service" && -x "$src/bin/apricott-gui" && -d "$src/assets/modules" ]] \
    || die "this script must stay inside the Apricott package folder (bin/ and assets/ not found next to it)."
  [[ -x "$src/bin/apricott-modhost" ]] \
    || die "this package has no bin/apricott-modhost (the mod host); it was built without it."

  local data="${XDG_DATA_HOME:-$HOME/.local/share}"
  local conf="${XDG_CONFIG_HOME:-$HOME/.config}"
  local dest="$HOME/.local/opt/apricott"
  local unit="$conf/systemd/user/apricott.service"
  local wp_script="$data/wireplumber/scripts/apricott/apricott-audio-handover.lua"
  local wp_conf="$conf/wireplumber/wireplumber.conf.d/90-apricott-handover.conf"
  local desktop="$data/applications/apricott.desktop"

  say "Installing Apricott $(cat "$src/VERSION" 2>/dev/null || echo) for ${USER:-$(id -un)}"

  check_binaries "$src"
  check_deps

  have_user_systemd && SYSTEMD=1 || SYSTEMD=0
  if [[ $SYSTEMD -eq 0 ]]; then
    warn "systemctl --user is not available here: the service will be installed but not started."
  fi

  # 1. Stop a running Apricott before replacing its files.
  if [[ $SYSTEMD -eq 1 ]] && systemctl --user is-active --quiet apricott.service; then
    say "Stopping the running Apricott service"
    systemctl --user stop apricott.service
  fi

  # 2. Copy the package to ~/.local/opt/apricott.
  if [[ "$src" == "$(cd "$dest" 2>/dev/null && pwd -P)" ]]; then
    say "Running from the installed copy; files stay in place"
  else
    say "Copying the program to $dest"
    mkdir -p "$(dirname "$dest")"
    local tmp="$dest.new.$$" old="$dest.old.$$"
    rm -rf -- "$tmp"
    cp -a -- "$src" "$tmp"
    # The source may be read-only (a mounted image, a packaged copy).
    chmod -R u+w -- "$tmp"
    if [[ -e "$dest" ]]; then mv -- "$dest" "$old"; fi
    mv -- "$tmp" "$dest"
    if [[ -e "$old" ]]; then chmod -R u+w -- "$old" 2>/dev/null || true; fi
    rm -rf -- "$old"
  fi

  # 3. WirePlumber hand-over hook.
  say "Installing the WirePlumber hook"
  put_file "$dest/wireplumber/apricott-audio-handover.lua" "$wp_script"
  put_file "$dest/wireplumber/90-apricott-handover.conf" "$wp_conf"

  # 4. systemd user service (no paths to fill in: it uses %h).
  say "Installing the user service $unit"
  put_file "$dest/systemd/apricott.service.in" "$unit"

  # 5. Icons and menu entry.
  say "Installing the icon and menu entry"
  local size
  for size in 32 64 128 256 512; do
    put_file "$dest/assets/icons/apricott-$size.png" "$data/icons/hicolor/${size}x${size}/apps/apricott.png"
  done
  local tmpdesk
  tmpdesk="$(mktemp)"
  write_desktop "$dest/share/apricott.desktop" "$dest/bin/apricott-gui" > "$tmpdesk"
  put_file "$tmpdesk" "$desktop"
  rm -f -- "$tmpdesk"
  command -v update-desktop-database >/dev/null && update-desktop-database -q "$data/applications" 2>/dev/null || true
  command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$data/icons/hicolor" 2>/dev/null || true

  # 6. Restart WirePlumber (loads the hook) and start Apricott.
  if [[ $SYSTEMD -eq 1 ]]; then
    systemctl --user daemon-reload
    systemctl --user reset-failed apricott.service 2>/dev/null || true
    if systemctl --user cat wireplumber.service >/dev/null 2>&1; then
      say "Restarting WirePlumber"
      systemctl --user restart wireplumber.service || warn "could not restart WirePlumber; log out and back in."
      sleep 1
    else
      warn "no wireplumber user service found; restart WirePlumber (or log out and in) to load the hook."
    fi
    if [[ $start -eq 1 ]]; then
      say "Starting Apricott"
      systemctl --user enable apricott.service >/dev/null 2>&1 || warn "could not enable apricott.service"
      if systemctl --user restart apricott.service; then
        sleep 2
        if ! systemctl --user is-active --quiet apricott.service; then
          warn "Apricott did not stay running. See: journalctl --user -u apricott -e"
        fi
      else
        warn "Apricott failed to start. See: journalctl --user -u apricott -e"
      fi
    else
      systemctl --user enable apricott.service >/dev/null 2>&1 || true
      say "Not started (--no-start). Start it with: systemctl --user start apricott.service"
    fi
  fi

  # 7. Optional Stream Deck rule.
  udev_rule "$udev" "$dest/share/60-apricott-streamdeck.rules"

  cat <<EOF

Apricott is installed in $dest

  Open the rack:     the "Apricott" entry in your app menu, or
                     "$dest/bin/apricott-gui"
  Service status:    systemctl --user status apricott
  Service log:       journalctl --user -u apricott -f
  Your racks:        $data/apricott/profiles
  Uninstall:         "$dest/uninstall.sh"
EOF
  if [[ $SYSTEMD -eq 0 ]]; then
    cat <<EOF

  systemd user services are not available, so Apricott was not started.
  Restart WirePlumber, then run "$dest/bin/apricott-service" in your session.
EOF
  fi
  if [[ ${#MISSING[@]} -gt 0 ]]; then
    printf '\nMissing pieces found earlier (Apricott may not work until they are installed):\n'
    printf '  - %s\n' "${MISSING[@]}"
  fi
}

# ---- helpers ----

say()  { printf '==> %s\n' "$*"; }
warn() { printf 'WARNING: %s\n' "$*" >&2; }
die()  { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

have_user_systemd() {
  command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1
}

# A backup name that does not exist yet: FILE.bak-YYYYmmdd-HHMMSS[-N]
backup_name() {
  local base n=1 b
  base="$1.bak-$(date +%Y%m%d-%H%M%S)"
  b="$base"
  while [[ -e "$b" ]]; do b="$base-$n"; n=$((n + 1)); done
  printf '%s' "$b"
}

# True if files $1 and $2 have the same contents.
same_file() {
  if command -v sha256sum >/dev/null; then
    [[ "$(sha256sum < "$1")" == "$(sha256sum < "$2")" ]]
  else
    [[ "$(<"$1")" == "$(<"$2")" ]]
  fi
}

# Install SRC as DEST (mode 644). A different existing DEST is backed up first.
put_file() {
  local src="$1" dest="$2"
  mkdir -p -- "$(dirname "$dest")"
  if [[ -e "$dest" ]] && ! same_file "$src" "$dest"; then
    local b
    b="$(backup_name "$dest")"
    cp -p -- "$dest" "$b"
    printf '    backed up the old %s to %s\n' "$(basename "$dest")" "$b"
  fi
  install -m644 -- "$src" "$dest"
}

# Quote a path for a .desktop Exec= line (Desktop Entry spec: double quotes,
# with \ " ` $ escaped by a backslash, then every \ doubled and % as %%).
desktop_quote() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  s="${s//\`/\\\`}"
  s="${s//\$/\\\$}"
  s="${s//\\/\\\\}"
  s="${s//%/%%}"
  printf '"%s"' "$s"
}

# The menu entry template with Exec= pointing at the installed GUI.
write_desktop() {
  local template="$1" exe="$2" line
  while IFS= read -r line || [[ -n "$line" ]]; do
    case "$line" in
      Exec=*) printf 'Exec=%s\n' "$(desktop_quote "$exe")" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done < "$template"
}

check_binaries() {
  local src="$1" b out
  for b in apricott-service apricott-gui apricott-modhost; do
    if command -v ldd >/dev/null; then
      out="$(ldd "$src/bin/$b" 2>&1 || true)"
      if grep -q 'not found' <<<"$out"; then
        warn "$b is missing system libraries:"
        grep 'not found' <<<"$out" | sed 's/^/      /' >&2
      fi
    fi
  done
  if ! out="$("$src/bin/apricott-service" --version 2>&1)"; then
    printf '%s\n' "$out" >&2
    die "apricott-service cannot run on this system (needs an x86_64 Linux with glibc 2.35 or newer)."
  fi
}

# Package-name hints per distro family.
DISTRO=other
detect_distro() {
  local id="" like=""
  if [[ -r /etc/os-release ]]; then
    # shellcheck source=/dev/null
    id="$(. /etc/os-release && printf '%s' "${ID:-}")"
    # shellcheck source=/dev/null
    like="$(. /etc/os-release && printf '%s' "${ID_LIKE:-}")"
  fi
  case " $id $like " in
    *" arch "*) DISTRO=arch ;;
    *" debian "*|*" ubuntu "*) DISTRO=debian ;;
    *" fedora "*|*" rhel "*) DISTRO=fedora ;;
    *" suse "*|*" opensuse "*) DISTRO=suse ;;
  esac
}

# hint ARCH DEBIAN FEDORA SUSE
hint() {
  case "$DISTRO" in
    arch) printf 'sudo pacman -S %s' "$1" ;;
    debian) printf 'sudo apt install %s' "$2" ;;
    fedora) printf 'sudo dnf install %s' "$3" ;;
    suse) printf 'sudo zypper install %s' "$4" ;;
    *) printf 'install the package providing it (Arch: %s, Debian/Ubuntu: %s, Fedora: %s)' "$1" "$2" "$3" ;;
  esac
}

have_lib() {
  if command -v ldconfig >/dev/null && grep -q "[[:space:]]$1 " < <(ldconfig -p 2>/dev/null); then return 0; fi
  local d
  for d in /usr/lib /usr/lib64 /usr/lib/x86_64-linux-gnu /lib/x86_64-linux-gnu /lib64; do
    [[ -e "$d/$1" ]] && return 0
  done
  return 1
}

MISSING=()
missing() { MISSING+=("$1 -- $2"); warn "$1 not found. To fix: $2"; }

check_deps() {
  detect_distro
  check_versions
  local t tools=()
  for t in pw-cli pw-metadata pw-dump; do
    command -v "$t" >/dev/null || tools+=("$t")
  done
  [[ ${#tools[@]} -eq 0 ]] || missing "PipeWire tools (${tools[*]})" \
    "$(hint pipewire pipewire-bin pipewire-utils pipewire-tools)"
  command -v wpctl >/dev/null || missing "wpctl (WirePlumber tool)" \
    "$(hint wireplumber wireplumber wireplumber wireplumber)"
  command -v python3 >/dev/null || missing "python3 (used by the uninstaller to clean up)" \
    "$(hint python python3 python3 python3)"
  have_lib libasound.so.2 || missing "ALSA library" "$(hint alsa-lib 'libasound2t64 (or libasound2)' alsa-lib alsa)"
  local alsa_pw=0 f
  for f in /usr/share/alsa/alsa.conf.d/*pipewire* /etc/alsa/conf.d/*pipewire*; do
    [[ -e "$f" ]] && alsa_pw=1 && break
  done
  [[ $alsa_pw -eq 1 ]] || missing "PipeWire ALSA plugin (pipewire-alsa)" "$(hint pipewire-alsa pipewire-alsa pipewire-alsa pipewire-alsa)"
  have_lib libxkbcommon-x11.so.0 || missing "libxkbcommon-x11 (needed by the rack window)" \
    "$(hint libxkbcommon-x11 libxkbcommon-x11-0 libxkbcommon-x11 libxkbcommon-x11-0)"
  local x11=()
  have_lib libXcursor.so.1 || x11+=(libXcursor)
  have_lib libXrandr.so.2 || x11+=(libXrandr)
  have_lib libXi.so.6 || x11+=(libXi)
  [[ ${#x11[@]} -eq 0 ]] || missing "X11 libraries ${x11[*]} (needed by the rack window)" \
    "$(hint 'libxcursor libxrandr libxi' 'libxcursor1 libxrandr2 libxi6' 'libXcursor libXrandr libXi' 'libXcursor1 libXrandr2 libXi6')"
  have_lib libvulkan.so.1 || have_lib libEGL.so.1 || missing "Vulkan or OpenGL (EGL) driver for the rack window" \
    "$(hint 'vulkan-icd-loader mesa' 'libvulkan1 mesa-vulkan-drivers' 'vulkan-loader mesa-vulkan-drivers' 'libvulkan1 Mesa-vulkan-device-select')"
}

# True if version $1 >= $2 (dotted numbers; missing parts count as 0).
ver_ge() {
  local IFS=. i
  local -a a b
  read -r -a a <<<"$1"
  read -r -a b <<<"$2"
  for i in 0 1 2; do
    local x="${a[i]:-0}" y="${b[i]:-0}"
    x="${x%%[!0-9]*}"; y="${y%%[!0-9]*}"
    (( 10#${x:-0} > 10#${y:-0} )) && return 0
    (( 10#${x:-0} < 10#${y:-0} )) && return 1
  done
  return 0
}

# First x.y[.z] in the input.
first_version() { grep -oE '[0-9]+\.[0-9]+(\.[0-9]+)?' | head -1 || true; }

# Installed version of package $1 from the system package manager, if any.
pkg_version() {
  local p
  for p in "$@"; do
    if command -v pacman >/dev/null; then
      pacman -Q "$p" 2>/dev/null | awk '{print $2}' | sed 's/^[0-9]*://' | first_version
    elif command -v dpkg-query >/dev/null; then
      dpkg-query -W -f='${db:Status-Abbrev} ${Version}\n' "$p" 2>/dev/null \
        | awk '$1 ~ /^ii/ {print $2}' | sed 's/^[0-9]*://' | first_version
    elif command -v rpm >/dev/null; then
      rpm -q --qf '%{VERSION}\n' "$p" 2>/dev/null | grep -v 'not installed' | first_version
    fi
  done | head -1
}

# Running PipeWire library version ("Linked with" line), or the package's.
pipewire_version() {
  local v=""
  if command -v pipewire >/dev/null; then
    v="$(pipewire --version 2>/dev/null | grep -i 'linked' | first_version)"
    [[ -n "$v" ]] || v="$(pipewire --version 2>/dev/null | first_version)"
  fi
  if [[ -z "$v" ]] && command -v pw-cli >/dev/null; then
    v="$(pw-cli --version 2>/dev/null | grep -i 'linked' | first_version)"
  fi
  [[ -n "$v" ]] || v="$(pkg_version pipewire libpipewire-0.3-0t64 libpipewire-0.3-0 pipewire-libs)"
  printf '%s' "$v"
}

wireplumber_version() {
  local v=""
  if command -v wireplumber >/dev/null; then
    v="$(wireplumber --version 2>/dev/null | grep -i 'linked' | first_version)"
    [[ -n "$v" ]] || v="$(wireplumber --version 2>/dev/null | first_version)"
  fi
  [[ -n "$v" ]] || v="$(pkg_version wireplumber)"
  printf '%s' "$v"
}

# Refuses (unless --force) when PipeWire or WirePlumber is too old.
check_versions() {
  local pw wp old=()
  pw="$(pipewire_version)"
  wp="$(wireplumber_version)"
  if [[ -z "$pw" ]]; then
    command -v pipewire >/dev/null || have_lib libpipewire-0.3.so.0 \
      || missing "PipeWire" "$(hint pipewire pipewire pipewire pipewire)"
    warn "could not tell which PipeWire version is installed (Apricott needs $PIPEWIRE_MIN or newer)."
  elif ! ver_ge "$pw" "$PIPEWIRE_MIN"; then
    old+=("PipeWire $pw (needs $PIPEWIRE_MIN or newer)")
  fi
  if [[ -z "$wp" ]]; then
    if command -v wireplumber >/dev/null; then
      warn "could not tell which WirePlumber version is installed (Apricott needs $WIREPLUMBER_MIN or newer)."
    else
      missing "WirePlumber" "$(hint wireplumber wireplumber wireplumber wireplumber)"
    fi
  elif ! ver_ge "$wp" "$WIREPLUMBER_MIN"; then
    old+=("WirePlumber $wp (needs $WIREPLUMBER_MIN or newer)")
  fi
  [[ ${#old[@]} -gt 0 ]] || return 0
  local o
  for o in "${old[@]}"; do printf 'Too old: %s\n' "$o" >&2; done
  if [[ $FORCE -eq 1 ]]; then
    warn "installing anyway (--force); audio routing may not work."
    MISSING+=("${old[@]}")
  else
    die "this system's PipeWire/WirePlumber is too old for Apricott. Update your system (a newer distro release), or run with --force to install anyway."
  fi
}

udev_rule() {
  local mode="$1" rule="$2" target=/etc/udev/rules.d/60-apricott-streamdeck.rules
  if [[ -e "$target" ]] && same_file "$rule" "$target"; then
    say "Stream Deck udev rule already installed"
    return 0
  fi
  if [[ "$mode" == ask ]]; then
    if [[ -t 0 ]]; then
      local ans
      read -r -p "Install the udev rule so Apricott can use an Elgato Stream Deck? (needs sudo) [y/N] " ans || ans=
      [[ "$ans" == [yY]* ]] && mode=yes || mode=no
    else
      mode=no
    fi
  fi
  if [[ "$mode" != yes ]]; then
    say "Skipped the Stream Deck udev rule (install later with: $HOME/.local/opt/apricott/install.sh --udev)"
    return 0
  fi
  if ! command -v sudo >/dev/null; then
    warn "sudo not found; as root run: install -m644 '$rule' $target && udevadm control --reload-rules && udevadm trigger"
    return 0
  fi
  if sudo install -m644 -- "$rule" "$target"; then
    sudo udevadm control --reload-rules 2>/dev/null || true
    sudo udevadm trigger 2>/dev/null || true
    say "Stream Deck udev rule installed; unplug and re-plug the Stream Deck."
  else
    warn "could not install the udev rule."
  fi
}

main "$@"
exit
