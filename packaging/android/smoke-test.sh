#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs the APK on the running emulator or phone, gives it usage access,
# starts Vaultime and checks that the core opened its data, asked the usage
# plugin and nothing crashed, that the page hears where the bars are when
# the screen turns, and that back on the first page leaves it running.
# Saves what the screen shows to the second argument.
#
#   packaging/android/smoke-test.sh <apk> [screenshot.png]
set -euo pipefail

apk=${1:?usage: smoke-test.sh <apk> [screenshot.png]}
shot=${2:-vaultime-android.png}
package=com.vaultime.app
# How long the core may take to register the device, in seconds.
start_budget=90
# How long the page may take to paint after that, in seconds.
paint_wait=8
# How often to give usage access until Android keeps it.
grant_tries=10
# How long the broadcasts after boot and install may take, in seconds.
idle_budget=120
# How long Android may take to show the home screen after back, in seconds.
back_wait=3
# How long the page may take to hear of a turned screen, in seconds.
turn_wait=3

# Puts a system setting back as it was, unset included.
put_back() {
  if [ "$2" = null ]; then
    adb shell settings delete system "$1" >/dev/null
  else
    adb shell settings put system "$1" "$2"
  fi
}

# System settings a check changed, each with what it was, put back however
# the script ends, as this may be a phone.
changed=()
change() {
  changed+=("$1 $(adb shell settings get system "$1" | tr -d '\r')")
  adb shell settings put system "$1" "$2"
}
restore() {
  local i
  for ((i = ${#changed[@]} - 1; i >= 0; i--)); do
    put_back "${changed[i]%% *}" "${changed[i]#* }" || true
  done
  changed=()
}
trap restore EXIT

adb wait-for-device
adb install -r "$apk"
# A fresh emulator still works through its boot and install broadcasts,
# which may reset the app's ops, so usage access is given once they are
# through: the permission, and the op for the app and its user id, as the
# player turns it on in Android's settings.
timeout "$idle_budget" adb shell am wait-for-broadcast-idle >/dev/null || true
adb shell pm grant "$package" android.permission.PACKAGE_USAGE_STATS || true
granted=false
for _ in $(seq "$grant_tries"); do
  adb shell appops set "$package" GET_USAGE_STATS allow
  adb shell appops set --uid "$package" GET_USAGE_STATS allow
  if [[ $(adb shell appops get "$package" GET_USAGE_STATS) == *allow* ]]; then
    granted=true
    break
  fi
  sleep 1
done
$granted || echo "usage access did not stay on"
adb logcat -c
adb shell am start -W -n "$package/.MainActivity"

# The log is read whole before grep looks at it, as grep -q stops reading
# early and pipefail would count the cut-off writer as a miss.
started=false
for _ in $(seq "$start_budget"); do
  log=$(adb logcat -d)
  if grep -q "device registered" <<<"$log"; then
    started=true
    break
  fi
  sleep 1
done
sleep "$paint_wait"
adb exec-out screencap -p > "$shot"

log=$(adb logcat -d)
grep -iE "vaultime_lib|tauri|panicked|FATAL" <<<"$log" | tail -n 60 || true
grep "page environment" <<<"$log" || true
echo "usage access as Android has it: $(adb shell appops get "$package" GET_USAGE_STATS | tr -d '\r')"
status=0
$started || { echo "the core did not start"; status=1; }
# The core asked the Kotlin side of the usage plugin.
grep -q "usage access is on" <<<"$log" || { echo "the usage plugin did not answer"; status=1; }
if grep -qE "FATAL EXCEPTION|panicked" <<<"$log"; then
  echo "Vaultime crashed"
  status=1
fi
pid=$(adb shell pidof "$package" | tr -d '\r') || true
[ -n "$pid" ] || { echo "Vaultime is not running"; status=1; }

# Turning the screen moves the bars. The page keeps running and hears where
# they are now.
adb logcat -c
change accelerometer_rotation 0
change user_rotation 1
sleep "$turn_wait"
turned=$(adb logcat -d)
restore
grep "page environment" <<<"$turned" | tail -n 1 || true
grep -q "the page took it: true" <<<"$turned" || { echo "the page did not hear where the bars are after turning"; status=1; }
[ "$(adb shell pidof "$package" | tr -d '\r')" = "$pid" ] || { echo "Vaultime did not keep running when the screen turned"; status=1; }

# Back on the first page belongs to Android, which sends the app to the
# background and plays its back to home animation. The app keeps running, so
# opening it again finds the same page.
adb shell input keyevent KEYCODE_BACK
sleep "$back_wait"
resumed=$(adb shell dumpsys activity activities | grep -m1 ResumedActivity | tr -d '\r') || true
echo "after back: $resumed"
[[ $resumed == *"$package"* ]] && { echo "back on the first page did not leave Vaultime"; status=1; }
[ "$(adb shell pidof "$package" | tr -d '\r')" = "$pid" ] || { echo "Vaultime did not keep running after back"; status=1; }
launch=$(adb shell am start -W -n "$package/.MainActivity" | tr -d '\r')
[[ $launch == *"LaunchState: HOT"* ]] || { echo "opening Vaultime again did not find its page:"; echo "$launch"; status=1; }

if [ "$status" -eq 0 ]; then echo "Vaultime started on Android"; fi
exit "$status"
