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
# and backs up. For that it picks an app of the emulator as a game at the
# start. Then it plays that game while Vaultime is closed, removes the
# phone's backup from the server's database at DATABASE_URL, which holds
# only the phone's account, has the server refuse the phone's access
# token, and runs the pass in the background, which has to read the play,
# renew the sign-in and back the play up again: twice in a process its
# worker starts, the second time in the rare bucket, then in the process
# the window ran in, each time opening Vaultime in that process after.
# Saves what the screen shows at the start to the second argument, and the
# library beside it with -home and with -large-text in its name, and the
# Cloud page with -cloud. An emulator reaches a server on this machine at
# 10.0.2.2, a phone at localhost through a port adb carries back.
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
# How often to tap a game in the picker until its add button counts it.
pick_tries=3
# How long the picker may take to show its list of apps, in seconds.
list_wait=30
# How long the add button may take to count a picked game, in seconds.
pick_wait=3
# How often to fling the picker's list back to its top, and how long a
# drag of it takes from there, in milliseconds, slow enough that the list
# stops where the finger does.
list_flings=3
drag_ms=800
# How often to run an adb call that lost the device, and the pause before
# the first retry, which doubles after each, in seconds.
adb_tries=4
adb_retry_pause=2
# How long a device that left adb may take to come back, in seconds.
device_return_wait=30
# How often to look again or scroll for what to tap on a page, enough to
# go through Settings on a phone a third of the screen at a time.
scroll_tries=24
# How far down the screen, in percent of its height, a part has to lie for
# a tap, below the app bar also at the largest text size. WebView gives a
# part that scrolled under the bar the bounds it would have on screen, so
# a tap there lands on the bar.
tap_top_percent=30
# How long a sign-up, with its key stretching, and a backup may take, in seconds.
account_budget=60
# How long a pass in the background may take in a process its worker
# started, with the core's start, in seconds.
pass_budget=120
# How long Android may take to end Vaultime's process, in seconds.
end_wait=10
# How long the test plays the game it picked, in seconds.
play_secs=10
# Apps the emulator may bring, by label and package, the first installed of
# which the test picks as its game.
test_games=("Clock com.google.android.deskclock" "Clock com.android.deskclock"
  "Contacts com.google.android.contacts" "Contacts com.android.contacts")
# The account the phone makes on the test server.
test_user=phone-player
test_password=correct-horse-battery-staple

# Whether adb has the device, waiting a while for one that left it. The
# wait runs the adb binary, never the retries of the function below.
# shellcheck disable=SC2033 # timeout runs the adb binary, on purpose
device_here() {
  [ "$(command adb get-state 2>/dev/null)" = device ] ||
    timeout "$device_return_wait" adb wait-for-device >/dev/null 2>&1
}

# Whether the phone reaches the test server through a port adb carries
# back to this machine, which adb drops whenever it loses the device for
# a moment, so a page would find no server after that. The emulator
# reaches this machine at 10.0.2.2 without adb.
carried=false
case ${VAULTIME_TEST_SERVER:-} in
  localhost:* | 127.0.0.1:*) carried=true ;;
esac

# Carries the test server's port back to this machine again, after adb
# lost the device.
carry_port() {
  $carried || return 0
  local port=${VAULTIME_TEST_SERVER##*:}
  command adb reverse "tcp:$port" "tcp:$port" >/dev/null 2>&1 || true
}

# adb loses the device for a moment now and then and answers 255, without a
# word when the connection closed in the middle of a call. Such a call runs
# again after a pause, as a device adb still lists may take a few seconds
# to answer again, and each retry says so and carries the server's port
# again. A device that left adb and does not come back, as an emulator that
# died, ends the check at once, and a call that keeps failing is named.
# shellcheck disable=SC2032 # the two waits under timeout run the binary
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
      carry_port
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
      ((node_y > height * tap_top_percent / 100 && node_y < height * 5 / 6)) && return 0
      if ((node_y <= height * tap_top_percent / 100)); then scroll_page up; else scroll_page down; fi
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

# Waits for the fingerprint of the test server's certificate. Through a
# port adb carries, which adb may lose right after the emulator booted,
# a first try that shows none carries the port again and connects once
# more.
show_fingerprint() {
  local fingerprint=${VAULTIME_TEST_FINGERPRINT:-no fingerprint}
  show_node "$(named "$fingerprint")" down "$change_budget" && return 0
  $carried || return 1
  carry_port
  tap_node "$(named Connect)" && show_node "$(named "$fingerprint")" down "$change_budget"
}

# The activity in front, as Android lists it. Read whole first, as grep
# -m1 stops reading at its first match and pipefail would count the
# cut-off adb as a failure.
resumed_activity() {
  local activities
  activities=$(adb shell dumpsys activity activities | tr -d '\r') || return 0
  grep -m1 ResumedActivity <<<"$activities" || true
}

adb wait-for-device
adb install -r "$apk"
# A fresh emulator still works through its boot and install broadcasts,
# which may reset the app's ops, so usage access is given once they are
# through: the permission, and the op for the app and its user id, as the
# player turns it on in Android's settings.
# shellcheck disable=SC2033 # timeout runs the adb binary, past the retries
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
dump=$(adb shell dumpsys package "$package" | tr -d '\r') || true
flags=$(grep -m1 -E "^ +flags=\[" <<<"$dump") || true
[[ -n "$flags" && "$flags" != *ALLOW_BACKUP* ]] || { echo "Android may back Vaultime up: ${flags:-no flags}"; status=1; }

# The label and package of the game the test picks, set by pick_game.
game_label=
game_package=

# Picks the first app of test_games the emulator has.
pick_game() {
  local entry
  for entry in "${test_games[@]}"; do
    if adb shell pm path "${entry#* }" >/dev/null 2>&1; then
      game_label=${entry%% *}
      game_package=${entry#* }
      return 0
    fi
  done
  echo "the emulator has none of the apps the test plays: ${test_games[*]}"
  return 1
}

# The top and bottom of the part of the picker's list that shows, and the
# middle of its width, in pixels, as the element that scrolls it holds the
# list, which the accessibility tree names right after it.
list_frame() {
  local frame
  frame=$(grep -B1 -m1 'class="android.widget.ListView"' <<<"$1" | head -n 1)
  frame=$(grep -oE 'bounds="\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]"' <<<"$frame") || return 1
  read -r frame_left frame_top frame_right frame_bottom <<<"$(grep -oE '[0-9]+' <<<"$frame" | tr '\n' ' ')"
  frame_x=$(((frame_left + frame_right) / 2))
}

# Taps the row of the picker's list that shows this text. WebView gives a
# row that scrolled above the part of the list that shows bounds under the
# text the page lays over it, where a tap misses, and one further off no
# bounds at all. So the list goes back to its top, then down a drag at a
# time, until the middle of the row lies in the part that shows.
tap_listed() {
  local tree row left top right bottom y
  for _ in $(seq "$list_wait"); do
    tree=$(screen | sed 's/></>\n</g')
    list_frame "$tree" && break
    sleep 1
  done
  list_frame "$tree" || { echo "the picker shows no list" >&2; return 1; }
  for _ in $(seq "$list_flings"); do
    adb shell input swipe "$frame_x" $((frame_top + 8)) "$frame_x" $((frame_bottom - 8)) 100
  done
  sleep "$change_wait"
  for _ in $(seq "$scroll_tries"); do
    tree=$(screen | sed 's/></>\n</g')
    if ! list_frame "$tree"; then
      sleep 1
      continue
    fi
    row=$(grep -oE "$(named "$1")[^>]*bounds=\"\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]\"" <<<"$tree" | head -n 1) || true
    read -r left top right bottom <<<"$(grep -oE '[0-9]+' <<<"${row##*bounds=}" | tr '\n' ' ')"
    if [ -n "$row" ] && ((bottom > top)); then
      y=$(((top + bottom) / 2))
      if ((y > frame_top && y < frame_bottom)); then
        echo "tapping $1 at $(((left + right) / 2)),$y in the list from $frame_top to $frame_bottom" >&2
        adb shell input tap $(((left + right) / 2)) "$y"
        return 0
      fi
    fi
    adb shell input swipe "$frame_x" $((frame_bottom - 8)) "$frame_x" $(((frame_top + frame_bottom) / 2)) "$drag_ms"
    sleep 1
  done
  echo "the picker's list shows no $1" >&2
  return 1
}

# Taps the game in the picker and then its add button. A tap that still
# missed taps the game again only while the button counts no game, as a
# second tap would undo a first that took.
add_picked_game() {
  for _ in $(seq "$pick_tries"); do
    tap_listed "$game_label" || return 1
    if show_node "$(named "Add 1 game")" none "$pick_wait"; then
      adb shell input tap "$node_x" "$node_y"
      return 0
    fi
    show_node "$(named "Add 0 games")" none 1 || return 1
  done
  return 1
}

# A fresh install asks for games first. With the server, the test picks the
# app it plays later, as a phone backs up only once it holds play of its
# own. Put off, it opens the library, whose look colors the bars.
if [ -n "${VAULTIME_TEST_SERVER:-}" ]; then
  if ! pick_game || ! add_picked_game; then
    echo "the game to play could not be picked"
    describe_screen
    status=1
  fi
else
  tap_text "Not now" || echo "no setup to put off"
fi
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
if tap_text "Search games, notes and pages" && sleep "$change_wait" && grep -qE "$searching" <<<"$(screen)"; then
  closed=false
  for _ in 1 2; do
    adb shell input keyevent KEYCODE_BACK
    sleep "$back_wait"
    if ! grep -qE "$searching" <<<"$(screen)"; then
      closed=true
      break
    fi
  done
  resumed=$(resumed_activity)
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
resumed=$(resumed_activity)
echo "after back: $resumed"
[[ $resumed == *"$package"* ]] && { echo "back on the first page did not leave Vaultime"; status=1; }
# Android may end an app in the background to free memory, which is no fault
# of back. Any other end is, and Android says which it was.
kept=true
if [ "$(adb shell pidof "$package" | tr -d '\r')" != "$pid" ]; then
  kept=false
  dump=$(adb shell dumpsys activity exit-info "$package" | tr -d '\r') || true
  ended=$(grep -m1 -A1 " pid=$pid " <<<"$dump") || true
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
resumed=$(resumed_activity)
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

# The jobs WorkManager scheduled for Vaultime, one per line as the namespace
# JobScheduler keeps them in and their id, with a dash for none. Android 14
# and later show a job of WorkManager as "JOB
# androidx.work.systemjobscheduler:u0a209/1: ac6e98f
# @androidx.work.systemjobscheduler@org.vaultime.app/androidx.work...",
# older versions as "JOB #u0a209/1: ac6e98f
# org.vaultime.app/androidx.work...". WorkManager runs the hourly job only
# once its hour came, so a forced run of it does nothing, while the one Home
# asked for, which waits for Vaultime to stay closed a while, runs at once.
# Both run the same worker, which only the input that it runs after closing
# tells apart, see PassGate.
vaultime_jobs() {
  adb shell dumpsys jobscheduler | tr -d '\r' |
    grep -oE "JOB #?([A-Za-z0-9._]+:)?u[0-9]+a?[0-9]*/[0-9]+: [0-9a-f]+ (@[^@ ]*@)?$package/androidx\.work" |
    sed -E -e 's|^JOB #?([^:/]+):u[^/]*/([0-9]+):.*$|\1 \2|' -e 's|^JOB #?u[^/]*/([0-9]+):.*$|- \1|' | sort -u
}

# The complete backups the test server holds.
server_backups() {
  psql "$DATABASE_URL" -tAc "SELECT count(*) FROM cloud_backups WHERE status = 'complete'"
}

# The refresh tokens the test server replaced, one for each renewal.
renewals() {
  psql "$DATABASE_URL" -tAc "SELECT count(*) FROM cloud_refresh_tokens WHERE replaced_at IS NOT NULL"
}

# Moves the phone's live session to a family of its own on the test
# server, which holds only the phone's account. The server then refuses
# the access token the phone holds, which names the family it left, as one
# that ran out, while the refresh token still renews. So the pass has to
# renew the sign-in and keep the new one in the credential store, as after
# Vaultime stayed closed for longer than an access token lasts.
refuse_access() {
  psql "$DATABASE_URL" -qc "UPDATE cloud_refresh_tokens SET family_id = gen_random_uuid() WHERE revoked_at IS NULL AND replaced_at IS NULL"
}

# Runs the pass in the background: Home, which asks for the pass after
# closing, a play of the game while Vaultime is closed, the phone's backup
# removed from the server, its access token refused, the bucket `bucket`
# unless it is empty, then every job of Vaultime at once. With `cold`,
# Vaultime's process ends first, as Android ends a cached process to free
# memory, through su, which an emulator's image has. So a cold process
# starts for the worker, which sets up the certificate checks and the
# Keystore itself, without the window. With `kept`, the pass runs in the
# process the window ran in, which Android keeps after Home. The pass logs
# where it began and ended, reads the play, renews the sign-in and backs
# the play up again, and nothing crashes. A job run by force skips the
# scheduler's check of the network, and Android keeps the network from an
# app it takes for idle, as one in the rare bucket while the phone does not
# charge. Where Android says so, the pass may instead find the server out
# of reach and keep its work owed, which the next round then backs up.
# Then Vaultime opens in that process, on the core the worker shares, and
# comes to the front.
background_pass() {
  local process=$1 bucket=${2:-} jobs log window worker opened backups renewed resumed idle
  echo "== the pass in the background, $process${bucket:+, in the $bucket bucket}"
  adb shell input keyevent KEYCODE_HOME
  sleep "$back_wait"
  adb shell monkey -p "$game_package" -c android.intent.category.LAUNCHER 1 >/dev/null || return 1
  sleep "$play_secs"
  adb shell input keyevent KEYCODE_HOME
  sleep "$back_wait"
  psql "$DATABASE_URL" -qc "DELETE FROM cloud_backups" || return 1
  renewed=$(renewals) || return 1
  refuse_access || return 1
  [ -z "$bucket" ] || adb shell am set-standby-bucket "$package" "$bucket" || return 1
  idle=$(adb shell am get-inactive "$package" | tr -d '\r')
  echo "Android says: $idle"
  window=$(adb shell pidof "$package" | tr -d '\r')
  if [ "$process" = cold ]; then
    # Not by `am kill`, which Android notes as an end the user asked for.
    # WorkManager takes that for a force stop, so the process the jobs
    # start would cancel every job and schedule it anew, the forced ones
    # included, before their worker runs.
    [ -z "$window" ] || adb shell su 0 kill -9 "$window" || { echo "Vaultime's process did not end through su"; return 1; }
    for _ in $(seq "$end_wait"); do
      [ -z "$(adb shell pidof "$package" | tr -d '\r')" ] && break
      sleep 1
    done
    [ -z "$(adb shell pidof "$package" | tr -d '\r')" ] || { echo "Vaultime's process did not end"; return 1; }
  else
    [ -n "$window" ] || { echo "Android ended the window's process before the pass"; return 1; }
  fi
  jobs=$(vaultime_jobs)
  [ -n "$jobs" ] || { echo "WorkManager scheduled no job of Vaultime"; adb shell dumpsys jobscheduler | grep -F "$package" | head -n 20; return 1; }
  adb logcat -c
  # adb reads standard input, which would take the lines of the jobs after
  # the first.
  while read -r namespace id; do
    if [ "$namespace" = - ]; then
      adb shell cmd jobscheduler run -f "$package" "$id" </dev/null || return 1
    else
      adb shell cmd jobscheduler run -f -n "$namespace" "$package" "$id" </dev/null || return 1
    fi
  done <<<"$jobs"
  log=""
  for _ in $(seq "$pass_budget"); do
    log=$(adb logcat -d)
    grep -q "the pass in the background ended" <<<"$log" && break
    sleep 1
  done
  grep -E "the pass|the core opened|certificate checks|credential store|ledger key|panicked" <<<"$log" | tail -n 30 || true
  if ! grep -q "the pass in the background began" <<<"$log"; then
    echo "the pass did not begin, what WorkManager and Vaultime logged:"
    grep -E "WM-|PhoneSync|PassGate|SystemJobService|org\.vaultime\.app|[Vv]aultime|AndroidRuntime" <<<"$log" | tail -n 80
    # A reason of 10, an end the user asked for, makes WorkManager
    # schedule every job anew at the next start.
    echo "how Vaultime's last processes ended:"
    adb shell dumpsys activity exit-info "$package" | tr -d '\r' | grep -E "timestamp=|reason=" | head -n 8 || true
    return 1
  fi
  grep -q "the pass in the background ended" <<<"$log" || { echo "the pass did not end within $pass_budget seconds"; return 1; }
  if [ "$process" = cold ]; then
    grep -q "certificate checks set up" <<<"$log" || { echo "the worker did not set the certificate checks up"; return 1; }
    grep -q "the credential store opened" <<<"$log" || { echo "the worker did not open the credential store"; return 1; }
  fi
  grep -qE "the pass read the usage history, [1-9][0-9]* sessions" <<<"$log" || { echo "the pass read no play"; return 1; }
  if [[ $idle == *Idle=true* ]] &&
    grep -q "the pass did not back up to the cloud: offline" <<<"$log" &&
    grep -q "the pass in the background ended after .*, with work owed" <<<"$log"; then
    echo "Android kept the network from Vaultime while idle, and the pass kept its work owed"
  else
    [ "$(renewals)" -gt "$renewed" ] || { echo "the pass did not renew the sign-in"; return 1; }
    grep -q "the pass uploaded the cloud backup" <<<"$log" || { echo "the pass did not back the play up"; return 1; }
    backups=$(server_backups) || return 1
    echo "complete backups after the pass: $backups"
    [ "$backups" -ge 1 ] || { echo "the server holds no complete backup after the pass"; return 1; }
  fi
  if crashed "$log"; then
    report_crash " in the pass in the background" "$log"
    return 1
  fi
  worker=$(adb shell pidof "$package" | tr -d '\r')
  [ -n "$worker" ] || { echo "the worker's process ended before Vaultime opened in it"; return 1; }
  if [ "$process" = kept ] && [ "$worker" != "$window" ]; then
    echo "the pass ran in process $worker, not in the window's $window"
    return 1
  fi
  adb logcat -c
  open_from_launcher || adb shell am start -W "${launcher[@]}" || return 1
  sleep "$paint_wait"
  log=$(adb logcat -d)
  opened=$(adb shell pidof "$package" | tr -d '\r')
  [ "$opened" = "$worker" ] || { echo "Vaultime opened in process $opened, not in the worker's $worker"; return 1; }
  # A page that kept running comes back without painting anew.
  if [ "$process" = cold ]; then
    grep -q "page environment" <<<"$log" || { echo "the page did not paint in the worker's process"; return 1; }
  fi
  resumed=$(resumed_activity)
  [[ $resumed == *"$package"* ]] || { echo "Vaultime did not come to the front: $resumed"; return 1; }
  if crashed "$log"; then
    report_crash " opening in the worker's process" "$log"
    return 1
  fi
}

if [ -n "${VAULTIME_TEST_SERVER:-}" ] && [ "$status" -eq 0 ]; then
  if [ -z "${DATABASE_URL:-}" ]; then
    echo "the pass in the background needs the server's database at DATABASE_URL"
    status=1
  else
    # The second renews with what the first kept in the store's file, and
    # the last runs where the window opened after the second.
    background_pass cold || status=1
    [ "$status" -ne 0 ] || background_pass cold rare || status=1
    [ "$status" -ne 0 ] || background_pass kept || status=1
    adb shell am set-standby-bucket "$package" active || true
  fi
fi

if [ "$status" -eq 0 ]; then echo "Vaultime started on Android"; fi
exit "$status"
