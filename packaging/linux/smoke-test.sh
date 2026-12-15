#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs a Vaultime package on the current distro and checks that the app
# starts, migrates its database, keeps running and quits as at a logout.
# The AppImage has to run from its copy in the data folder, which a second
# AppImage started meanwhile leaves in place, and a later start has to take
# that copy again and remove the copies of other AppImage files. Where
# another user holds the copies' folder, it has to run from its mount and
# say why. Where it mounted itself, one more start has it extract itself,
# which has to run in place, as where FUSE is missing.
# Meant for throwaway containers, run as root. Where /dev/fuse is there,
# with SYS_ADMIN, the AppImage mounts itself as on a desktop, and elsewhere
# its runtime extracts it.
#
#   smoke-test.sh <package>   a .deb, .rpm or .AppImage file
set -euo pipefail

# Work on a copy, the package may sit on a read-only mount.
work=$(mktemp -d)
cp "$1" "$work/"
package="$work/$(basename "$1")"
# shellcheck source=/dev/null
. /etc/os-release
echo "== $PRETTY_NAME, $(basename "$package")"

case "$ID" in
  debian|ubuntu)
    export DEBIAN_FRONTEND=noninteractive
    # A mirror that stalls fails the check instead of holding it for hours.
    apt_opts=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30)
    apt-get "${apt_opts[@]}" update -qq
    apt-get "${apt_opts[@]}" install -y -qq xvfb xauth >/dev/null
    [[ "$package" == *.deb ]] && apt-get "${apt_opts[@]}" install -y -qq "$package" >/dev/null
    ;;
  fedora)
    dnf install -y -q xorg-x11-server-Xvfb xorg-x11-xauth xvfb-run >/dev/null
    [[ "$package" == *.rpm ]] && dnf install -y -q "$package" >/dev/null
    ;;
  opensuse*)
    # xvfb-run brings the X server and needs awk. AppImages rely on the
    # libraries every desktop has, fontconfig among them, which gtk3 brings in.
    zypper -q -n install xvfb-run gawk libgtk-3-0 >/dev/null
    [[ "$package" == *.rpm ]] && zypper -q -n --no-gpg-checks install "$package" >/dev/null
    ;;
  arch)
    # AppImages rely on the libraries every desktop has, which gtk3 brings in.
    pacman -Sy --noconfirm --needed -q xorg-server-xvfb xorg-xauth gtk3 >/dev/null
    ;;
  *)
    echo "unsupported distro: $ID" >&2
    exit 2
    ;;
esac

appimage=0
mounted=0
if [[ "$package" == *.AppImage ]]; then
  appimage=1
  chmod +x "$package"
  app=("$package")
  if [ -c /dev/fuse ]; then
    mounted=1
  fi
  # A home of the player's own, as on a desktop, where a CI runner's may
  # belong to another user, under which the AppImage makes no copy.
  HOME=$(mktemp -d /root/home.XXXXXX)
  export HOME
  unset XDG_DATA_HOME XDG_CACHE_HOME XDG_CONFIG_HOME XDG_STATE_HOME
else
  app=(vaultime)
fi

# Containers cannot create the nested namespaces WebKit's sandbox needs.
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
export LIBGL_ALWAYS_SOFTWARE=1
# How long the app gets to start tracking, then to show its window, then
# to quit, in seconds.
start_wait_secs=60
settle_secs=10
quit_wait_secs=60
# How long the X server gets to start, in seconds.
display_wait_secs=10
# How often the waits look, in seconds.
poll_secs=0.2
# Lines of output and log shown when the test fails.
log_tail_lines=40
# Every process of the app carries this variable, as a session's scope
# holds every process a desktop started for the app, the AppImage
# runtime's own included.
scope_marker=VAULTIME_SMOKE_SCOPE=1
# A user other than root, who holds no folder of the test.
other_uid=4242

log_dir="${XDG_DATA_HOME:-$HOME/.local/share}/com.vaultime.app/logs"
copies="${XDG_DATA_HOME:-$HOME/.local/share}/com.vaultime.app/appimage"
out=$(mktemp)

fail() {
  echo "smoke test FAILED: $1"
  # Where the AppImage runs from and why, which the tail may leave out.
  echo "--- the AppImage's start"
  cat "$out" "$log_dir"/*.log 2>/dev/null | grep -F "[vaultime_lib::appimage]" | awk '!seen[$0]++' || true
  echo "--- app output"; tail -n "$log_tail_lines" "$out"
  echo "--- app log"; tail -n "$log_tail_lines" "$log_dir"/*.log 2>/dev/null || true
  exit 1
}

# An X server that stays up while the app quits, as the desktop's does.
display_file=$(mktemp)
Xvfb -displayfd 3 -nolisten tcp 3>"$display_file" 2>/dev/null &
xvfb=$!
trap 'kill "$xvfb" 2>/dev/null || true' EXIT
deadline=$((SECONDS + display_wait_secs))
until [ -s "$display_file" ]; do
  [ "$SECONDS" -lt "$deadline" ] || fail "the X server did not start"
  sleep "$poll_secs"
done
display=$(head -n 1 "$display_file")
export DISPLAY=":$display"

# How often the log says $1.
log_count() {
  cat "$log_dir"/*.log 2>/dev/null | grep -c -- "$1" || true
}

# Whether process $1 runs, not counting one that ended but was not reaped.
running() {
  [ -r "/proc/$1/stat" ] && [ "$(sed 's/.*) //' "/proc/$1/stat" | cut -d' ' -f1)" != Z ]
}

# Process ids of the app's processes. Minimal images lack pgrep.
scope_pids() {
  local dir
  for dir in /proc/[0-9]*; do
    if grep -qxzF -- "$scope_marker" "$dir/environ" 2>/dev/null; then
      echo "${dir#/proc/}"
    fi
  done
}

# Process id of the running app itself.
app_pid() {
  local pid
  for pid in $(scope_pids); do
    if [ "$(cat "/proc/$pid/comm" 2>/dev/null)" = vaultime ] && running "$pid"; then
      echo "$pid"
      return
    fi
  done
}

# Starts the app, waits until it tracks and makes sure it keeps running.
# Says how long it took to track, in milliseconds.
start_app() {
  local before began
  before=$(log_count "tracking engine started")
  began=$(date +%s%3N)
  env "$scope_marker" "${app[@]}" >>"$out" 2>&1 &
  started=$!
  deadline=$((SECONDS + start_wait_secs))
  until [ "$(log_count "tracking engine started")" -gt "$before" ]; do
    [ "$SECONDS" -lt "$deadline" ] || fail "the app did not start tracking"
    sleep "$poll_secs"
  done
  started_ms=$(($(date +%s%3N) - began))
  # Give the window and webview time to come up, then make sure nothing died.
  sleep "$settle_secs"
  [ -n "$(app_pid)" ] || fail "the app did not keep running"
}

# The program the app runs.
app_exe() {
  readlink "/proc/$(app_pid)/exe" || true
}

# The copy of the AppImage the app runs from, if it runs from one.
app_copy() {
  local exe
  exe=$(app_exe)
  if [[ "$exe" == "$copies"/* ]]; then
    exe=${exe#"$copies"/}
    echo "$copies/${exe%%/*}"
  fi
}

# The copies of AppImage files in the data folder. Minimal images lack find.
copy_count() {
  local copy count=0
  for copy in "$copies"/[!.]*; do
    [ -d "$copy" ] && count=$((count + 1))
  done
  echo "$count"
}

# Starts a second AppImage file, which gets a copy of its own, while the app
# runs from its copy, as the login item, and checks that it ends as such a
# start does beside a running Vaultime and leaves that copy in place.
start_second() {
  local second="$work/Second.AppImage" pid status=0
  cp "$package" "$second"
  "$second" --minimized >>"$out" 2>&1 &
  pid=$!
  deadline=$((SECONDS + start_wait_secs + quit_wait_secs))
  while running "$pid"; do
    [ "$SECONDS" -lt "$deadline" ] || fail "the second AppImage did not end beside the app"
    sleep "$poll_secs"
  done
  wait "$pid" || status=$?
  [ "$status" -eq 0 ] || fail "the second AppImage ended with status $status"
  [ "$(app_copy)" = "$copy" ] || fail "the app no longer runs from its copy"
  [ "$(stat -c %i "$copy")" = "$made" ] || fail "the second AppImage replaced the copy the app runs from"
  [ "$(copy_count)" -eq 2 ] || fail "the second AppImage made no copy of its own"
  ! compgen -G "$copies/*/.vaultime-copy.run-*" >/dev/null || fail "a start handed to the app left its mark"
}

# Sends SIGTERM to every process of the app at once, as systemd does to a
# session's scope at a logout, which ends the AppImage's mount too, and
# checks that the app closed its sessions and ended as Quit in the tray does.
log_out() {
  local pid mount="" asked stopped
  pid=$(app_pid)
  [ -n "$pid" ] || fail "the app does not run"
  if [ "$mounted" -eq 1 ]; then
    mount=$(grep -o ' /tmp/\.mount_[^ ]*' /proc/mounts | head -n 1 | tr -d ' ' || true)
    [ -n "$mount" ] || fail "the AppImage is not mounted"
  fi
  asked=$(log_count "asks Vaultime to quit")
  stopped=$(log_count "tracking engine stopped")
  mapfile -t scope < <(scope_pids)
  kill -TERM "${scope[@]}" 2>/dev/null || true
  deadline=$((SECONDS + quit_wait_secs))
  while running "$pid"; do
    [ "$SECONDS" -lt "$deadline" ] || fail "the app did not quit at the logout"
    sleep "$poll_secs"
  done
  # The app is this script's child unless the AppImage's runtime extracted
  # it, which starts it as its own child.
  if [ "$pid" = "$started" ]; then
    local status=0
    wait "$pid" || status=$?
    [ "$status" -eq 0 ] || fail "the app ended with status $status at the logout"
  fi
  [ "$(log_count "asks Vaultime to quit")" -gt "$asked" ] || fail "the app did not hear the logout"
  [ "$(log_count "tracking engine stopped")" -gt "$stopped" ] || fail "the app ended before it closed its sessions"
  if [ -n "$mount" ] && grep -q " $mount " /proc/mounts; then
    fail "the logout left the AppImage mounted"
  fi
  # The rest of the scope, which systemd ends with SIGKILL after its wait.
  mapfile -t scope < <(scope_pids)
  [ "${#scope[@]}" -eq 0 ] || kill -KILL "${scope[@]}" 2>/dev/null || true
}

# Asks the app alone to quit, as the tray's Quit does, and waits until it
# and the rest of its scope ended.
quit_app() {
  local pid
  pid=$(app_pid)
  [ -n "$pid" ] || fail "the app does not run"
  kill -TERM "$pid" 2>/dev/null || fail "the app ended before it was asked to quit"
  deadline=$((SECONDS + quit_wait_secs))
  while [ -n "$(scope_pids)" ]; do
    [ "$SECONDS" -lt "$deadline" ] || fail "the app did not quit"
    sleep "$poll_secs"
  done
}

# Starts the AppImage as its runtime extracts it, as without FUSE, which
# it runs from in place, as the runtime keeps that folder until the app
# ended, and logs out.
run_extracted() {
  local was=$mounted before
  before=$(log_count "runs in place from the folder its runtime extracted")
  export APPIMAGE_EXTRACT_AND_RUN=1
  mounted=0
  start_app
  [[ "$(app_exe)" == "${TMPDIR:-/tmp}"/appimage_extracted_* ]] || fail "the extracted AppImage runs $(app_exe), not what its runtime extracted"
  [ "$(log_count "runs in place from the folder its runtime extracted")" -gt "$before" ] || fail "the log does not say the AppImage runs in place"
  log_out
  unset APPIMAGE_EXTRACT_AND_RUN
  mounted=$was
}

if [ "$appimage" -eq 1 ] && [ "$mounted" -eq 0 ]; then
  run_extracted
  echo "AppImage extracted and run in place, tracking after $started_ms ms"
  crashes=$(grep -iE "panicked|crashed|segmentation" "$out" || true)
  [ -z "$crashes" ] || fail "the app crashed: $crashes"
  echo "smoke test passed"
  exit 0
fi

start_app
first_ms=$started_ms
if [ "$appimage" -eq 1 ]; then
  copy=$(app_copy)
  [ -n "$copy" ] || fail "the app runs $(app_exe), not its copy of the AppImage"
  grep -qs "runs from its copy of the AppImage" "$log_dir"/*.log || fail "the log does not name the copy"
  made=$(stat -c %i "$copy")
  start_second
fi
log_out

if [ "$appimage" -eq 1 ]; then
  # The copy of another AppImage, which no Vaultime runs from.
  mkdir -p "$copies/0.0.1-0000000000000000/usr/bin"
  start_app
  [ "$(app_copy)" = "$copy" ] || fail "the second start runs from another copy"
  [ "$(stat -c %i "$copy")" = "$made" ] || fail "the second start made the copy again"
  [ "$(copy_count)" -eq 1 ] || fail "the copies of other AppImage files stayed"
  log_out
  # Each start that got up removed the mark it left in the copy.
  for mark in "$copy"/.vaultime-copy.run-*; do
    [ ! -e "$mark" ] || fail "a start that got up left its mark at $mark"
  done
  [ "$(log_count "never got up")" -eq 0 ] || fail "a start took one that got up for one that did not"
  second_ms=$started_ms
  size=$(du -sb "$copy" | cut -f1)

  # A copies' folder another user holds, which no start may run from.
  rm -rf "$copies"
  mkdir -m 700 "$copies"
  chown "$other_uid" "$copies"
  before=$(log_count "runs from the AppImage's own mount")
  start_app
  [ -z "$(app_copy)" ] || fail "the app runs from a copy in a folder another user holds"
  [ "$(log_count "runs from the AppImage's own mount")" -gt "$before" ] || fail "the log does not say why the app runs from its mount"
  quit_app
  rm -rf "$copies"

  run_extracted
  echo "AppImage mounted, then extracted, copy of $size bytes, tracking after $first_ms ms at the first start and $second_ms ms at the second"
  grep -h "copied the AppImage" "$log_dir"/*.log || fail "the log does not say what the start copied"
fi

crashes=$(grep -iE "panicked|crashed|segmentation" "$out" || true)
[ -z "$crashes" ] || fail "the app crashed: $crashes"

echo "smoke test passed"
