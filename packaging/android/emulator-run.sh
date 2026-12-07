#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs smoke-test.sh on the emulator CI started for each APK named, the
# first with the test server of VAULTIME_TEST_SERVER carried to it when one
# is set, each next one on a fresh install without it, as the first already
# backed up. Screenshots of a next one carry its name. When a check fails,
# it says whether the emulator still runs, what adb sees, how much memory
# and disk the runner has left and what the kernel ended for memory, so the
# log tells an emulator that died, whose own output stands above, from a
# fault of the app. It never runs a check again.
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
  pgrep -af qemu-system || echo "no emulator runs any more, its own output stands above"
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

# Starts the first APK as it comes, with the server.
first() {
  if [ -n "${VAULTIME_TEST_SERVER:-}" ]; then
    local port=${VAULTIME_TEST_SERVER##*:}
    adb reverse "tcp:$port" "tcp:$port" || return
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
if [ "$status" -ne 0 ]; then
  describe_runner
fi
exit "$status"
