#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs smoke-test.sh on the emulator CI started, with the test server of
# VAULTIME_TEST_SERVER carried to it when one is set. When the check fails,
# it says whether the emulator still runs, what adb sees, how much memory
# and disk the runner has left and what the kernel ended for memory, so the
# log tells an emulator that died, whose own output stands above, from a
# fault of the app. It never runs the check again.
#
#   packaging/android/emulator-run.sh <apk> <screenshot.png>
set -euo pipefail

usage="usage: emulator-run.sh <apk> <screenshot.png>"
apk=${1:?$usage}
shot=${2:?$usage}
here=$(cd "$(dirname "$0")" && pwd)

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

status=0
if [ -n "${VAULTIME_TEST_SERVER:-}" ]; then
  port=${VAULTIME_TEST_SERVER##*:}
  adb reverse "tcp:$port" "tcp:$port" || status=$?
fi
if [ "$status" -eq 0 ]; then
  bash "$here/smoke-test.sh" "$apk" "$shot" || status=$?
fi
if [ "$status" -ne 0 ]; then
  describe_runner
fi
exit "$status"
