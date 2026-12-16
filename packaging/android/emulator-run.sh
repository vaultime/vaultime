#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs smoke-test.sh on the emulator CI started for each APK named, the
# first with the test server of VAULTIME_TEST_SERVER when one is set, each
# next one on a fresh install without it, as the first already backed up.
# The emulator reaches a server on this machine at 10.0.2.2 by itself, a
# server at localhost through a port adb carries back. Screenshots of a
# next one carry its name. Once all started, clock-check.sh sets the clock
# while the last one is closed and restarts the emulator, to see Android
# tell it of both. When a check fails, it says whether the emulator still
# runs, what adb sees, how much memory and disk the runner has left and
# what the kernel ended for memory, so the log tells an emulator that died,
# whose own output the job prints after, from a fault of the app. It never
# runs a check again.
#
#   packaging/android/emulator-run.sh <screenshot.png> <apk> [apk ...]
set -euo pipefail

usage="usage: emulator-run.sh <screenshot.png> <apk> [apk ...]"
shot=${1:?$usage}
shift
if [ "$#" -eq 0 ]; then
  echo "$usage" >&2
  exit 1
fi
here=$(cd "$(dirname "$0")" && pwd)
package=org.vaultime.app

# What the runner shows of the emulator and of its own room.
describe_runner() {
  echo "--- the emulator"
  pgrep -af qemu-system || echo "no emulator runs any more, the job prints its own output after"
  echo "--- adb"
  adb devices -l || true
  echo "--- memory"
  free -m || true
  echo "--- disk"
  df -h / "${RUNNER_TEMP:-/tmp}" || true
  echo "--- processes the kernel ended for memory"
  local kernel
  if kernel=$(sudo -n dmesg 2>/dev/null); then
    grep -iE "out of memory|killed process" <<<"$kernel" | tail -n 20 || echo "none"
  else
    echo "the kernel log could not be read"
  fi
}

# How long the test server gets to answer before the phone uses it, in
# seconds.
server_wait_secs=60

# Waits until the test server on this runner answers on `port`, else prints
# its log, which the job keeps at VAULTIME_SERVER_LOG, and fails.
await_server() {
  local port=$1
  for _ in $(seq "$server_wait_secs"); do
    curl -fsk -o /dev/null "https://127.0.0.1:$port/healthz" && return 0
    sleep 1
  done
  echo "the test server did not answer on port $port within $server_wait_secs seconds"
  [ -z "${VAULTIME_SERVER_LOG:-}" ] || cat "$VAULTIME_SERVER_LOG" || true
  return 1
}

# Starts the first APK as it comes, with the server.
first() {
  if [ -n "${VAULTIME_TEST_SERVER:-}" ]; then
    local port=${VAULTIME_TEST_SERVER##*:}
    await_server "$port" || return
    case $VAULTIME_TEST_SERVER in
      localhost:* | 127.0.0.1:*) adb reverse "tcp:$port" "tcp:$port" || return ;;
    esac
  fi
  bash "$here/smoke-test.sh" "$1" "$shot"
}

# Starts a next APK on a fresh install, without the server.
next() {
  echo "== $(basename "$1")"
  adb uninstall "$package" >/dev/null || return
  VAULTIME_TEST_SERVER='' bash "$here/smoke-test.sh" "$1" "${shot%.png}-$(basename "$1" .apk).png"
}

status=0
first "$1" || status=$?
shift
for apk in "$@"; do
  [ "$status" -eq 0 ] || break
  next "$apk" || status=$?
done
if [ "$status" -eq 0 ]; then
  echo "== the clock log"
  bash "$here/clock-check.sh" || status=$?
fi
if [ "$status" -ne 0 ]; then
  describe_runner
fi
exit "$status"
