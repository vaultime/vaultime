#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Checks on the emulator that Android tells a closed Vaultime when its clock
# is set and when it starts, which Vaultime notes in clock-log. Vaultime is
# installed and was opened once, as smoke-test.sh leaves it. This closes it
# without stopping it, which would keep Android's messages from it, sets the
# clock a day ahead, restarts the emulator and checks that the log got a
# line for each. Then it force stops Vaultime, sets the clock back and opens
# it, which notes that it was stopped, and puts the clock back. It needs
# root and restarts the device, so it runs on an emulator only.
#
#   packaging/android/clock-check.sh
set -euo pipefail

package=org.vaultime.app
launcher=(-a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n "$package/.MainActivity")
clock_log=/data/data/$package/clock-log
# How far ahead the clock is set, in seconds.
ahead_secs=86400
# How far a noted clock may lie from the one set, in milliseconds, as
# setting it and reading it back take a moment.
noted_slack_ms=10000
# How long the broadcasts after a set or a start may take, in seconds.
idle_budget=120
# How long the emulator may take to start again, in seconds.
boot_budget=300
# How long Vaultime's process may take to end once killed, in seconds.
end_wait_secs=10
# How often to ask adbd to answer as root, about a second apart.
root_tries=30
# How long one wait for the device or its answer may take, in seconds.
adb_wait_secs=10

if [ "$(adb shell getprop ro.boot.qemu | tr -d '\r')" != 1 ] && [ "$(adb shell getprop ro.kernel.qemu | tr -d '\r')" != 1 ]; then
  echo "clock-check.sh sets the clock and restarts the device, so it runs on an emulator only" >&2
  exit 1
fi

# adbd as root, which reads Vaultime's data folder and may set the clock.
# adbd restarts for it, and adb may lose the device meanwhile and fail with
# "unable to connect for root", so it asks again until a shell answers as
# root.
as_root() {
  for _ in $(seq "$root_tries"); do
    adb root >/dev/null 2>&1 || true
    if timeout "$adb_wait_secs" adb wait-for-device 2>/dev/null &&
      [ "$(timeout "$adb_wait_secs" adb shell id -u 2>/dev/null | tr -d '\r')" = 0 ]; then
      return 0
    fi
    adb reconnect offline >/dev/null 2>&1 || true
    sleep 1
  done
  echo "adbd did not answer as root"
  return 1
}

lines() {
  adb shell cat "$clock_log" 2>/dev/null | tr -d '\r' || true
}

boot_count() {
  adb shell settings get global boot_count | tr -d '\r'
}

# The wall clock less the time since the start, in milliseconds, as
# precise as the slack needs.
started_ms() {
  local now since
  now=$(adb shell date +%s | tr -d '\r')
  since=$(adb shell cat /proc/uptime | tr -d '\r')
  since=${since%% *}
  echo $(((now - ${since%.*}) * 1000))
}

# Whether the log has a line of this kind in this start whose clock lies
# within the slack of the phone's clock now.
noted() {
  local kind=$1 boot=$2 started
  started=$(started_ms)
  lines | awk -v kind="$kind" -v boot="$boot" -v started="$started" -v slack="$noted_slack_ms" '
    $1 == kind && $2 == boot && ($3 - started <= slack && started - $3 <= slack) { found = 1 }
    END { exit !found }'
}

# Waits for such a line as long as the broadcasts may take, as Android
# hands them out a moment later.
wait_noted() {
  for _ in $(seq "$idle_budget"); do
    noted "$1" "$2" && return 0
    sleep 1
  done
  return 1
}

# Sets the wall clock to this time in seconds since 1970, in UTC.
set_clock() {
  adb shell date -u "$(date -u -d "@$1" +%m%d%H%M%Y.%S)" >/dev/null
}

auto_time=""
# Puts the clock back however the script ends, and shows the log.
# shellcheck disable=SC2317,SC2329 # the trap below runs it
put_back() {
  local code=$?
  set_clock "$(date -u +%s)" || code=1
  if [ -n "$auto_time" ] && [ "$auto_time" != null ]; then
    adb shell settings put global auto_time "$auto_time" || code=1
  fi
  echo "--- clock-log"
  lines
  exit "$code"
}

as_root
boot=$(boot_count)
# Read whole first, as grep -q stops reading early and pipefail would
# count the cut-off writer as a miss.
opened=$(lines)
grep -qE "^(start|seen|set) $boot " <<<"$opened" || { echo "opening Vaultime noted no line of this start: $opened"; exit 1; }

# Home, then end the process in the background as Android does to free
# memory, which leaves Vaultime able to hear Android. By a kill as root,
# as adbd is now, not by `am kill`, which Android notes as an end the user
# asked for and WorkManager takes for a force stop.
adb shell input keyevent KEYCODE_HOME
pid=$(adb shell pidof "$package" | tr -d '\r')
[ -z "$pid" ] || adb shell kill -9 "$pid" || { echo "Vaultime's process did not end through a kill"; exit 1; }
closed=false
for _ in $(seq "$end_wait_secs"); do
  if [ -z "$(adb shell pidof "$package" | tr -d '\r')" ]; then
    closed=true
    break
  fi
  sleep 1
done
$closed || { echo "Vaultime could not be closed"; exit 1; }

auto_time=$(adb shell settings get global auto_time | tr -d '\r')
trap put_back EXIT
adb shell settings put global auto_time 0
set_clock $(($(date -u +%s) + ahead_secs))
status=0
wait_noted set "$boot" || { echo "the clock set while Vaultime was closed noted no line"; status=1; }

# Started again once Android counted the start and finished it, as right
# after the reboot the old start may still answer.
adb reboot
restarted=""
for _ in $(seq "$boot_budget"); do
  sleep 1
  restarted=$(timeout 10 adb shell settings get global boot_count 2>/dev/null | tr -d '\r') || continue
  if [[ $restarted =~ ^[0-9]+$ ]] && [ "$restarted" -gt "$boot" ] &&
    [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; then
    break
  fi
done
if ! [[ $restarted =~ ^[0-9]+$ ]] || [ "$restarted" -le "$boot" ]; then
  echo "the emulator did not start again"
  exit 1
fi
as_root
wait_noted start "$restarted" || { echo "the start noted no line"; status=1; }

# Force stopped, Vaultime hears of no set until it opens again, which notes
# that it was stopped.
adb shell am force-stop "$package"
set_clock "$(date -u +%s)"
adb shell am start -W "${launcher[@]}" >/dev/null
wait_noted stopped "$restarted" || { echo "opening Vaultime after a force stop noted no line"; status=1; }
if [ "$status" -eq 0 ]; then echo "Android told a closed Vaultime of a set clock and a start, and it noted a force stop"; fi
exit "$status"
