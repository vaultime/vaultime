#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs the APK on the running emulator or phone, gives it usage access,
# starts Vaultime and checks that the core opened its data, asked the usage
# plugin and nothing crashed, that Android's own backup leaves it out, that
# the library colors the bars, that the page lies below the status bar and
# hears where the bars are and its size when the screen turns, of a larger
# text size and of a larger display size, each without starting the page
# anew, that back closes the search first, and that back on the first page
# leaves it running.
# With a Vaultime server the phone reaches at VAULTIME_TEST_SERVER, which
# answers with a certificate of its own whose fingerprint it logged as
# VAULTIME_TEST_FINGERPRINT, it also turns cloud backup on, connects, trusts
# the certificate once the page shows that fingerprint, creates an account
# and backs up.
# Saves what the screen shows at the start to the second argument, and the
# library beside it with -home and with -large-text in its name, and the
# Cloud page with -cloud.
#
#   packaging/android/smoke-test.sh <apk> [screenshot.png]
set -euo pipefail

apk=${1:?usage: smoke-test.sh <apk> [screenshot.png]}
shot=${2:-vaultime-android.png}
home_shot=${shot%.png}-home.png
large_text_shot=${shot%.png}-large-text.png
cloud_shot=${shot%.png}-cloud.png
package=org.vaultime.app
# Starts it by its name, where the launcher's icon cannot be tapped.
launcher=(-a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n "$package/.MainActivity")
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
# How long the page may take to hear of a turned screen, a new text size or
# a new display size, in seconds.
change_budget=15
# How long to wait for what a tap opens, in seconds.
change_wait=3
# How long the library may take to color the bars, in seconds.
look_budget=30
# How often to look for what to tap while WebView builds its accessibility tree.
tap_tries=5
# How often to run an adb call that lost the device, and the pause before
# the first retry, which doubles after each, in seconds.
adb_tries=4
adb_retry_pause=2
# How long a device that left adb may take to come back, in seconds.
device_return_wait=30
# How often to look again or scroll for what to tap on a page, enough to
# go through Settings on a phone a third of the screen at a time.
scroll_tries=24
# How long a sign-up, with its key stretching, and a backup may take, in seconds.
account_budget=60
# The account the phone makes on the test server.
test_user=phone-player
test_password=correct-horse-battery-staple

# Whether adb has the device, waiting a while for one that left it.
device_here() {
  [ "$(command adb get-state 2>/dev/null)" = device ] ||
    timeout "$device_return_wait" adb wait-for-device >/dev/null 2>&1
}

# adb loses the device for a moment now and then and answers 255, without a
# word when the connection closed in the middle of a call. Such a call runs
# again after a pause, as a device adb still lists may take a few seconds
# to answer again, and each retry says so. A device that left adb and does
# not come back, as an emulator that died, ends the check at once, and a
# call that keeps failing is named.
adb() {
  local code try pause=$adb_retry_pause
  for ((try = 1; try <= adb_tries; try++)); do
    command adb "$@" && return 0
    code=$?
    [ "$code" -eq 255 ] || return "$code"
    if ! device_here; then
      echo "the device left adb during: adb $*" >&2
      command adb devices -l >&2 || true
      return 255
    fi
    if ((try < adb_tries)); then
      echo "adb answered 255 to try $try of: adb $*, trying again in $pause s" >&2
      sleep "$pause"
      pause=$((pause * 2))
    fi
  done
  echo "adb kept answering 255 to: adb $*" >&2
  command adb devices -l >&2 || true
  return 255
}

# Puts a system setting back as it was, unset included, and reads it again
# to see that it took: the value it had, or for one that was unset anything
# but the value the check set, as Android may write its default in its place.
# Android may still be settling a turn of the screen and write over it, so it
# tries again for as long as the page may take to hear of a change.
put_back() {
  local now try
  for ((try = 1; try <= change_budget; try++)); do
    if [ "$2" = null ]; then
      adb shell settings delete system "$1" >/dev/null || return 1
    else
      adb shell settings put system "$1" "$2" || return 1
    fi
    now=$(adb shell settings get system "$1") || return 1
    now=${now%$'\r'}
    if [ "$2" = null ]; then
      [ "$now" != "$3" ] && return 0
    else
      [ "$now" = "$2" ] && return 0
    fi
    sleep 1
  done
  return 1
}

# The display size wm overrides the screen's own with, or reset for none.
density_override() {
  local densities override
  densities=$(adb shell wm density) || return 1
  override=$(sed -nE 's/^Override density: ([0-9]+)\r?$/\1/p' <<<"$densities")
  echo "${override:-reset}"
}

# Puts the display size back and reads it again to see that it took.
put_back_density() {
  local now
  adb shell wm density "$1" >/dev/null || return 1
  now=$(density_override) || return 1
  [ "$now" = "$1" ]
}

# System settings a check changed, each with what it was and what the check
# set, put back however the script ends, as this may be a phone.
changed=()
change() {
  local before
  before=$(adb shell settings get system "$1")
  changed+=("$1 ${before%$'\r'} $2")
  adb shell settings put system "$1" "$2"
}
# The display size a check changed from, a phone's own included, or reset
# where it had none, which wm puts back.
density_before=""
# Puts back what the checks changed and fails when any of it did not take,
# naming it, so a phone is never left changed without a word. What did not
# take stays listed for the next try. A device that left adb ends it at
# once, after the short wait of the adb wrapper, rather than once for each
# setting.
restore() {
  local i name was set failed=()
  [ "${#changed[@]}" -gt 0 ] || [ -n "$density_before" ] || return 0
  if ! device_here; then
    echo "the device left adb, so these stay as the checks set them: ${changed[*]%% *} ${density_before:+display size}" >&2
    return 1
  fi
  for ((i = ${#changed[@]} - 1; i >= 0; i--)); do
    read -r name was set <<<"${changed[i]}"
    if ! put_back "$name" "$was" "$set"; then
      echo "could not put back $name to $was" >&2
      failed=("${changed[i]}" "${failed[@]}")
    fi
  done
  changed=("${failed[@]}")
  if [ -n "$density_before" ]; then
    if put_back_density "$density_before"; then
      density_before=""
    else
      echo "could not put back the display size to $density_before" >&2
      failed+=(density)
    fi
  fi
  [ "${#failed[@]}" -eq 0 ]
}
# Keeps the status the script ends with, or fails a passing one whose
# settings did not go back.
# shellcheck disable=SC2317,SC2329 # the trap below runs it
finish() {
  local code=$?
  restore || { [ "$code" -ne 0 ] || code=1; }
  exit "$code"
}
trap finish EXIT

# What the screen shows, as Android's accessibility tree reads the page.
screen() {
  adb shell uiautomator dump /sdcard/vaultime-screen.xml >/dev/null
  adb exec-out cat /sdcard/vaultime-screen.xml
  adb shell rm -f /sdcard/vaultime-screen.xml
}

# Taps what shows this text on the screen and looks again while WebView
# builds its accessibility tree. Fails when nothing shows it.
tap_text() {
  local tree node try
  for ((try = 0; try < tap_tries; try++)); do
    tree=$(screen)
    if node=$(grep -oE "(text|content-desc)=\"$1\"[^>]*bounds=\"\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]\"" <<<"$tree"); then
      node=${node%%$'\n'*}
      read -r left top right bottom <<<"$(grep -oE '[0-9]+' <<<"${node##*bounds=}" | tr '\n' ' ')"
      adb shell input tap $(((left + right) / 2)) $(((top + bottom) / 2))
      return 0
    fi
    sleep 1
  done
  return 1
}

# Whether this log shows Vaultime crashing: a fatal exception of its process,
# not of another app on the emulator, a native crash of it, as an abort, or a
# panic of its core.
crashed() {
  local fatal
  fatal=$(grep -A2 "FATAL EXCEPTION" <<<"$1") || true
  grep -q "Process: $package" <<<"$fatal" || grep -qF ">>> $package <<<" <<<"$1" ||
    grep -q "panicked" <<<"$1"
}

# Says that Vaultime crashed, where, and why as far as this log tells: the
# errors of the core's start, among them each line of a panic as its hook
# writes it.
report_crash() {
  echo "Vaultime crashed$1"
  grep -E " E vaultime_lib::boot *: " <<<"$2" || echo "the log holds no error of the core's start"
}

# The log since it was cleared, once this pattern shows in it or the budget
# for a change ran out.
log_once() {
  local log
  for _ in $(seq "$change_budget"); do
    log=$(adb logcat -d)
    grep -qE -- "$1" <<<"$log" && break
    sleep 1
  done
  printf '%s' "$log"
}

# The last width and height of the page without the keyboard in this log.
window_size() {
  grep -oE -- '--window-(width|height) [0-9.]+' <<<"$1" | tail -n 2 | awk '{ print $2 }' | tr '\n' ' '
}

# The width and height of the screen in pixels.
screen_size() {
  local size
  size=$(adb shell wm size | tr -d '\r' | tail -n 1)
  size=${size##* }
  echo "${size%x*} ${size#*x}"
}

# Opens Vaultime by its icon, on the home screen or in the list of all apps
# that a swipe up opens. Android keeps a task in the background on back only
# when the home screen started it, which no adb command can be.
open_from_launcher() {
  local width height
  adb shell input keyevent KEYCODE_HOME
  sleep 1
  tap_text Vaultime && return 0
  read -r width height <<<"$(screen_size)"
  adb shell input swipe $((width / 2)) $((height * 9 / 10)) $((width / 2)) $((height / 5)) 300
  sleep 1
  tap_text Vaultime && return 0
  # Further down the list, which runs in alphabetical order.
  adb shell input swipe $((width / 2)) $((height * 4 / 5)) $((width / 2)) $((height / 4)) 300
  sleep 1
  tap_text Vaultime
}

# The pattern of what shows this text, for show_node.
named() {
  printf '(text|content-desc)="%s"' "$1"
}

# Scrolls the page slowly, so it stops where the finger lifts, toward what
# lies further down or up.
scroll_page() {
  local width height x upper lower
  read -r width height <<<"$(screen_size)"
  x=$((width / 2))
  upper=$((height / 3))
  lower=$((height * 2 / 3))
  if [ "$1" = down ]; then
    adb shell input swipe "$x" "$lower" "$x" "$upper" 800
  else
    adb shell input swipe "$x" "$upper" "$x" "$lower" 800
  fi
}

# Brings what this pattern of its attributes names, like 'text="Connect"',
# clear of the app bar and the tab bar and leaves its middle in node_x and
# node_y. While it is nowhere on screen, the page scrolls the way the second
# argument says, down or up, as often as the third argument says. With none
# it waits in place, as for the bars or a dialog, and takes it anywhere.
# With a fourth argument it looks only past the first part that shows that
# text, as for the fields of the second form on a page. A part the page has
# scrolled away is in the tree too, without a size, so it counts as nowhere,
# and a swipe that leaves the screen as it was turns the search around.
show_node() {
  local way=${2:-down} tries=${3:-$scroll_tries} after=${4:-} tree seen='' found node left top right bottom width height
  read -r width height <<<"$(screen_size)"
  for _ in $(seq "$tries"); do
    tree=$(screen | sed 's/></>\n</g')
    if [ "$tree" = "$seen" ]; then
      case $way in
        down) way=up ;;
        up) way=down ;;
      esac
    fi
    seen=$tree
    if [ -n "$after" ]; then
      tree=$(sed -En "/$(named "$after")/,\$p" <<<"$tree")
    fi
    node=
    while read -r found; do
      read -r left top right bottom <<<"$(grep -oE '[0-9]+' <<<"${found##*bounds=}" | tr '\n' ' ')"
      if ((right > left && bottom > top)); then
        node=$found
        break
      fi
    done < <(grep -oE "$1[^>]*bounds=\"\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]\"" <<<"$tree")
    if [ -n "$node" ]; then
      node_x=$(((left + right) / 2))
      node_y=$(((top + bottom) / 2))
      echo "looking for $1: at $left,$top $right,$bottom of $width x $height" >&2
      [ "$way" = none ] && return 0
      ((node_y > height / 8 && node_y < height * 5 / 6)) && return 0
      if ((node_y <= height / 8)); then scroll_page up; else scroll_page down; fi
    elif [ "$way" != none ]; then
      echo "looking for $1: not on the screen" >&2
      scroll_page "$way"
    fi
    sleep 1
  done
  return 1
}

# Taps what show_node brings into view.
tap_node() {
  show_node "$@" && adb shell input tap "$node_x" "$node_y"
}

# Closes the keyboard, which takes back for itself while it is up. The
# page heard of its height last.
hide_keyboard() {
  local keyboard
  sleep "$change_wait"
  keyboard=$(adb logcat -d | grep -oE -- '--keyboard [0-9.]+' | tail -n 1 | awk '{ print $2 }') || true
  if awk -v height="${keyboard:-0}" 'BEGIN { exit !(height > 0) }'; then
    adb shell input keyevent KEYCODE_BACK
    sleep "$change_wait"
  fi
}

# What the screen shows, each part with its kind and bounds, for a check
# that could not find what it looked for.
describe_screen() {
  screen | sed 's/></>\n</g' | grep -oE '(text|content-desc)="[^"]*"|class="[^"]*"|checkable="true"|bounds="[^"]*"' |
    paste -sd' ' | sed 's/ text=/\ntext=/g' | grep -vE '^text="" content-desc="" ' | head -n 150 || true
}

# Types into the field of this label once a tap focused it, then closes the
# keyboard, so no swipe lands on it. A third argument names the part of the
# page the field lies past.
type_into() {
  tap_node "$(named "$1")" down "$scroll_tries" "${3:-}" || return 1
  sleep 1
  adb shell input text "$2"
  hide_keyboard
}

# Waits for the fingerprint of the test server's certificate. adb sometimes
# loses the port it carries back to the runner right after the emulator
# booted, and the page then finds no server, so a first try that shows none
# carries the port again and connects once more.
show_fingerprint() {
  local fingerprint=${VAULTIME_TEST_FINGERPRINT:-no fingerprint}
  show_node "$(named "$fingerprint")" down "$change_budget" && return 0
  adb reverse "tcp:${VAULTIME_TEST_SERVER##*:}" "tcp:${VAULTIME_TEST_SERVER##*:}" >/dev/null || true
  tap_node "$(named Connect)" && show_node "$(named "$fingerprint")" down "$change_budget"
}

adb wait-for-device
adb install -r "$apk"
# A fresh emulator still works through its boot and install broadcasts,
# which may reset the app's ops, so usage access is given once they are
# through: the permission, and the op for the app and its user id, as the
# player turns it on in Android's settings.
timeout "$idle_budget" adb shell am wait-for-broadcast-idle >/dev/null || true
# Right after the install a call may not take yet, so each try may fail and
# the next asks again.
adb shell pm grant "$package" android.permission.PACKAGE_USAGE_STATS || true
granted=false
for _ in $(seq "$grant_tries"); do
  adb shell appops set "$package" GET_USAGE_STATS allow || true
  adb shell appops set --uid "$package" GET_USAGE_STATS allow || true
  if [[ $(adb shell appops get "$package" GET_USAGE_STATS) == *allow* ]]; then
    granted=true
    break
  fi
  sleep 1
done
$granted || echo "usage access did not stay on"
adb logcat -c
from_home=true
if ! open_from_launcher; then
  from_home=false
  adb shell am start -W "${launcher[@]}"
fi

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
$from_home || { echo "the launcher's icon of Vaultime could not be tapped"; status=1; }
$started || { echo "the core did not start"; status=1; }
# The core asked the Kotlin side of the usage plugin, which answers either way.
grep -qE "usage access is (on|off)" <<<"$log" || { echo "the usage plugin did not answer"; status=1; }
# The cloud backup needs both.
grep -q "certificate checks set up" <<<"$log" || { echo "the certificate checks were not set up"; status=1; }
grep -q "the credential store opened" <<<"$log" || { echo "the credential store did not open"; status=1; }
if crashed "$log"; then
  report_crash "" "$log"
  status=1
fi
# The activity moved the page down from under the status bar.
margin_top=$(grep -oE "margins [0-9]+ [0-9]+" <<<"$log" | tail -n 1 | awk '{ print $3 }') || true
[ "${margin_top:-0}" -gt 0 ] || { echo "the page lies under the status bar"; status=1; }
pid=$(adb shell pidof "$package" | tr -d '\r') || true
[ -n "$pid" ] || { echo "Vaultime is not running"; status=1; }
# Android's own backup leaves it out, so a new phone never signs as this one.
flags=$(adb shell dumpsys package "$package" | tr -d '\r' | grep -m1 -E "^ +flags=\[") || true
[[ -n "$flags" && "$flags" != *ALLOW_BACKUP* ]] || { echo "Android may back Vaultime up: ${flags:-no flags}"; status=1; }

# A fresh install asks for games first. Put off, it opens the library, whose
# look colors the bars.
tap_text "Not now" || echo "no setup to put off"
painted=false
for _ in $(seq "$look_budget"); do
  log=$(adb logcat -d)
  if grep -q "the bars take" <<<"$log"; then
    painted=true
    break
  fi
  sleep 1
done
sleep "$paint_wait"
adb exec-out screencap -p > "$home_shot"
grep "the bars take" <<<"$log" || true
$painted || { echo "the page did not color the bars"; status=1; }
if crashed "$log"; then
  report_crash " in the library" "$log"
  status=1
fi

# Turning the screen moves the bars. The page keeps running and hears where
# they are now.
adb logcat -c
change accelerometer_rotation 0
change user_rotation 1
# Its size without the keyboard, which picks the shell, is wider than high
# once the page heard of it.
for _ in $(seq "$change_budget"); do
  turned=$(adb logcat -d)
  read -r turned_width turned_height <<<"$(window_size "$turned")"
  awk -v width="${turned_width:-0}" -v height="${turned_height:-0}" 'BEGIN { exit !(width > height && height > 0) }' && break
  sleep 1
done
restore || status=1
grep "page environment" <<<"$turned" | tail -n 1 || true
grep -q "the page took it: true" <<<"$turned" || { echo "the page did not hear where the bars are after turning"; status=1; }
awk -v width="${turned_width:-0}" -v height="${turned_height:-0}" 'BEGIN { exit !(width > height && height > 0) }' ||
  { echo "the page did not hear the size of the turned window"; status=1; }
grep -q "page environment attached" <<<"$turned" && { echo "Vaultime started its page anew when the screen turned"; status=1; }
[ "$(adb shell pidof "$package" | tr -d '\r')" = "$pid" ] || { echo "Vaultime did not keep running when the screen turned"; status=1; }

# The page grows its text with the text size the player picks, without a
# restart.
adb logcat -c
change font_scale 2.0
scaled=$(log_once "--os-text-scale 2.00, the page took it: true")
sleep "$paint_wait"
adb exec-out screencap -p > "$large_text_shot"
restore || status=1
grep "page environment" <<<"$scaled" | tail -n 1 || true
grep -q -- "--os-text-scale 2.00, the page took it: true" <<<"$scaled" || { echo "the page did not hear of the larger text"; status=1; }
grep -q "page environment attached" <<<"$scaled" && { echo "Vaultime started its page anew when the text grew"; status=1; }
[ "$(adb shell pidof "$package" | tr -d '\r')" = "$pid" ] || { echo "Vaultime did not keep running when the text grew"; status=1; }

# A larger display size makes the window fewer CSS pixels wide, which the
# page hears without a restart.
read -r narrow_before _ <<<"$(window_size "$(adb logcat -d)")"
densities=$(adb shell wm density | tr -d '\r') || true
physical=$(grep -oE "Physical density: [0-9]+" <<<"$densities" | grep -oE "[0-9]+$") || true
override=$(grep -oE "Override density: [0-9]+" <<<"$densities" | grep -oE "[0-9]+$") || true
current=${override:-$physical}
if [ -n "$current" ] && [ -n "$narrow_before" ]; then
  adb logcat -c
  density_before=${override:-reset}
  adb shell wm density $((current * 13 / 10))
  denser=""
  for _ in $(seq "$change_budget"); do
    denser=$(adb logcat -d)
    read -r narrow_after _ <<<"$(window_size "$denser")"
    awk -v before="$narrow_before" -v after="${narrow_after:-0}" 'BEGIN { exit !(after > 0 && after < before) }' && break
    sleep 1
  done
  restore || status=1
  grep "page environment" <<<"$denser" | tail -n 1 || true
  awk -v before="$narrow_before" -v after="${narrow_after:-0}" 'BEGIN { exit !(after > 0 && after < before) }' ||
    { echo "the page did not hear of the larger display size"; status=1; }
  grep -q "page environment attached" <<<"$denser" && { echo "Vaultime started its page anew at a new display size"; status=1; }
  [ "$(adb shell pidof "$package" | tr -d '\r')" = "$pid" ] || { echo "Vaultime did not keep running at a new display size"; status=1; }
  sleep "$change_wait"
else
  echo "the display size or the page's width could not be read"
  status=1
fi

# Back closes the search over the page before it leaves the app. The
# keyboard the search opens with may take the first back for itself.
searching='(text|content-desc)="Close the search"'
if tap_text "Search games, pages and settings" && sleep "$change_wait" && grep -qE "$searching" <<<"$(screen)"; then
  closed=false
  for _ in 1 2; do
    adb shell input keyevent KEYCODE_BACK
    sleep "$back_wait"
    if ! grep -qE "$searching" <<<"$(screen)"; then
      closed=true
      break
    fi
  done
  resumed=$(adb shell dumpsys activity activities | grep -m1 ResumedActivity | tr -d '\r') || true
  [[ $resumed == *"$package"* ]] || { echo "back left Vaultime with the search open: $resumed"; status=1; }
  $closed || { echo "back did not close the search"; status=1; }
else
  echo "the search could not be opened"
  status=1
fi

# Back on the first page belongs to Android, which sends the app to the
# background and plays its back to home animation. The app keeps running, so
# opening it again finds the same page.
adb shell input keyevent KEYCODE_BACK
sleep "$back_wait"
resumed=$(adb shell dumpsys activity activities | grep -m1 ResumedActivity | tr -d '\r') || true
echo "after back: $resumed"
[[ $resumed == *"$package"* ]] && { echo "back on the first page did not leave Vaultime"; status=1; }
# Android may end an app in the background to free memory, which is no fault
# of back. Any other end is, and Android says which it was.
kept=true
if [ "$(adb shell pidof "$package" | tr -d '\r')" != "$pid" ]; then
  kept=false
  ended=$(adb shell dumpsys activity exit-info "$package" | tr -d '\r' | grep -m1 -A1 " pid=$pid ") || true
  echo "Vaultime ended in the background: $ended"
  [[ $ended == *LOW_MEMORY* ]] || { echo "Vaultime did not keep running after back"; status=1; }
fi
# Starting the process or the activity anew would lose the page. Android
# notes each start of an activity as displayed, but not bringing a running
# one back.
adb logcat -c
open_from_launcher || { echo "the launcher's icon of Vaultime could not be tapped again"; status=1; }
sleep "$back_wait"
launch=$(adb logcat -d | grep "Displayed $package/" || true)
if $kept && [ -n "$launch" ]; then
  echo "opening Vaultime again started it anew: $launch"
  status=1
fi
resumed=$(adb shell dumpsys activity activities | grep -m1 ResumedActivity | tr -d '\r') || true
[[ $resumed == *"$package"* ]] || { echo "opening Vaultime again did not bring it to the front: $resumed"; status=1; }
if $kept && [ "$(adb shell pidof "$package" | tr -d '\r')" != "$pid" ]; then
  echo "Vaultime did not keep running when opened again"
  status=1
fi

if [ -n "${VAULTIME_TEST_SERVER:-}" ]; then
  adb logcat -c
  cloud=false
  if ! tap_node "$(named Settings)" none; then
    echo "Settings could not be opened"
  # The switch itself, by its id or as the part that can be checked,
  # else its label.
  elif ! show_node "$(named 'Use cloud backup')" ||
    ! { tap_node 'checkable="true"' none 2 'Use cloud backup' ||
      tap_node "$(named 'Use cloud backup')" none 2; } ||
    ! show_node "$(named 'Connect and sign in on the Cloud page in the menu.')" none "$change_budget"; then
    echo "cloud backup could not be turned on"
  elif ! tap_node "$(named Up)" none || ! tap_node "$(named 'Cloud backup')" none "$change_budget"; then
    echo "the Cloud page could not be opened"
  elif ! type_into 'Server address' "$VAULTIME_TEST_SERVER" || ! tap_node "$(named Connect)"; then
    echo "Connect could not be tapped"
  elif ! show_fingerprint; then
    echo "the page did not show the fingerprint the server logged"
  elif ! tap_node "$(named 'Trust this certificate')"; then
    echo "the certificate could not be trusted"
  elif ! type_into Username "$test_user" 'Create an account' ||
    ! type_into Password "$test_password" 'Create an account' ||
    ! type_into 'Password again' "$test_password" 'Create an account' ||
    ! tap_node "$(named 'Create account')"; then
    echo "the account could not be made"
  elif ! tap_node "$(named 'I keep my recovery key where only I can reach it.')" none "$account_budget" ||
    ! tap_node "$(named Done)" none; then
    echo "the recovery key could not be put away"
  elif ! tap_node "$(named 'Back up now')" up "$change_budget"; then
    echo "Back up now could not be tapped"
  # The page says so at its top.
  elif ! for _ in 1 2 3; do scroll_page up; done ||
    ! show_node 'text="Cloud backup uploaded with [^"]*"' none "$account_budget"; then
    echo "the backup did not go up"
  else
    cloud=true
  fi
  $cloud || describe_screen
  adb exec-out screencap -p > "$cloud_shot"
  log=$(adb logcat -d)
  grep -iE "cloud|certificate|panicked" <<<"$log" | tail -n 30 || true
  $cloud || status=1
  if crashed "$log"; then
    report_crash " on the Cloud page" "$log"
    status=1
  fi
fi

if [ "$status" -eq 0 ]; then echo "Vaultime started on Android"; fi
exit "$status"
