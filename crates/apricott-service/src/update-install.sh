# The updater's installer: runs install.sh, checks the new service stays up,
# puts the previous version back if it doesn't.
#   MODE(systemd|plain) PKG CACHE VERSION DEST PID [SERVICE ARGS...]
# CACHE/result gets "CODE VERSION": 0 ok, R put back, 90 no copy kept, 91 another update running, 92 couldn't put back.
set -u
shopt -s nullglob
# finish (or roll back) even if the session is going away
trap '' HUP TERM
mode=$1 pkg=$2 cache=$3 version=$4 dest=$5 pid=$6
shift 6
log="$cache/install.log" result="$cache/result" prev="$dest.previous"
new_pid=""

note() { printf '==> updater: %s\n' "$*" >> "$log"; }
say_result() { printf '%s %s\n' "$1" "$version" > "$result.tmp" && mv -f "$result.tmp" "$result"; }

# one installer at a time: another one may be halfway through DEST
if other="$(cat "$cache/running" 2>/dev/null)" && [[ -n $other && $other != "$$" ]] \
    && tr '\0' '\n' < "/proc/$other/cmdline" 2>/dev/null | grep -qx apricott-update; then
  printf '==> updater: another update (process %s) is still running\n' "$other" >> "$log"
  say_result 91
  exit 1
fi
echo $$ > "$cache/running"
trap 'rm -f "$cache/running"' EXIT

have_systemd() { command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1; }

# install.sh enables apricott.service; a service run by hand stays that way
enabled=""
if [[ $mode == plain ]] && have_systemd; then
  enabled="$(systemctl --user is-enabled apricott.service 2>/dev/null || true)"
fi
run_installer() {
  bash "$1/install.sh" --no-start --no-udev </dev/null >>"$log" 2>&1
  local rc=$?
  case "$enabled" in
    ""|enabled|linked*) ;;
    enabled-runtime)
      systemctl --user disable apricott.service >/dev/null 2>&1
      systemctl --user enable --runtime apricott.service >/dev/null 2>&1 || true ;;
    *) systemctl --user disable apricott.service >/dev/null 2>&1 || true ;;
  esac
  # install.sh leaves these behind when it stops halfway
  rm -rf -- "$dest".new.* "$dest".old.*
  return $rc
}

start_service() {
  if [[ $mode == systemd ]]; then
    systemctl --user reset-failed apricott.service 2>/dev/null
    systemctl --user start apricott.service
  else
    # keeps the old service's stdout/stderr
    setsid "$dest/bin/apricott-service" "$@" </dev/null &
    new_pid=$!
  fi
}

stop_service() {
  if [[ $mode == systemd ]]; then
    systemctl --user stop apricott.service
    return
  fi
  local p=$1 i
  [[ -n $p ]] || return 0
  kill "$p" 2>/dev/null
  # the service gives its mod hosts up to 15 s to save recordings
  for i in $(seq 100); do
    kill -0 "$p" 2>/dev/null || return 0
    sleep 0.2
  done
  kill -9 "$p" 2>/dev/null
}

# A whole kept copy, safe to put back.
kept() { [[ -x "$prev/bin/apricott-service" && -s "$prev/VERSION" && -f "$prev/install.sh" ]]; }

# Put the previous copy back and let its own installer restore the rest.
# Fails without leaving DEST missing.
restore_previous() {
  if ! kept; then
    note "no complete copy of the previous version to put back"
    return 1
  fi
  local old
  old="$(cat "$prev/VERSION")"
  rm -rf -- "$dest.failed"
  if [[ -e $dest ]] && ! mv -- "$dest" "$dest.failed"; then
    note "can't move $version aside, so $old was not put back"
    return 1
  fi
  if ! mv -- "$prev" "$dest"; then
    mv -- "$dest.failed" "$dest"
    note "can't move $old back, so $version stays installed"
    return 1
  fi
  rm -rf -- "$dest.failed"
  note "put back $old"
  run_installer "$dest" || note "the previous version's installer reported a problem"
}

# The new service answers, and is still the same running instance a while later.
stays_up() {
  "$prev/bin/apricott-service" --ping 30 >/dev/null 2>&1 || return 1
  local before
  if [[ $mode == systemd ]]; then
    before="$(systemctl --user show -p MainPID -p NRestarts --value apricott.service)"
  fi
  sleep 10
  if [[ $mode == systemd ]]; then
    systemctl --user is-active --quiet apricott.service || return 1
    [[ "$(systemctl --user show -p MainPID -p NRestarts --value apricott.service)" == "$before" ]] || return 1
  else
    kill -0 "$new_pid" 2>/dev/null || return 1
  fi
  "$prev/bin/apricott-service" --ping 5 >/dev/null 2>&1
}

: > "$log"
rm -rf -- "$prev" "$prev.tmp"
if ! cp -a -- "$dest" "$prev.tmp" || ! mv -- "$prev.tmp" "$prev"; then
  note "can't keep a copy of the installed version"
  rm -rf -- "$prev" "$prev.tmp"
  say_result 90
  exit 1
fi

run_installer "$pkg"
rc=$?
if [[ $rc -ne 0 ]]; then
  if kept && [[ "$(cat "$dest/VERSION" 2>/dev/null)" != "$(cat "$prev/VERSION")" ]]; then
    restore_previous || rc=92
  else
    rm -rf -- "$prev"
  fi
  say_result "$rc"
  # install.sh may have stopped it; a hand-run service never was
  [[ $mode == systemd ]] && start_service
  exit 1
fi

say_result 0
[[ $mode == plain ]] && stop_service "$pid"
start_service "$@"
# the previous version's own binary asks: it is known to work
if stays_up; then
  note "Apricott $version is running"
  rm -rf -- "$prev"
  exit 0
fi

note "Apricott $version didn't start or didn't stay up"
stop_service "$new_pid"
if restore_previous; then
  say_result R
else
  say_result 92
fi
start_service "$@"
