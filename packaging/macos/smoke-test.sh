#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Opens a Vaultime disk image and checks that the app in it is signed as a
# whole, that each program in it runs on Apple silicon and Intel Macs alike,
# and that it starts, migrates its database, starts tracking and keeps
# running.
# Meant for a CI runner, as it starts the app with the runner's account.
#
#   smoke-test.sh <dmg>
set -euo pipefail

# How long the app gets to start tracking, and then to show its window, in seconds.
start_wait_secs=60
settle_secs=10
# Lines of output and log shown when the test fails.
log_tail_lines=40
# The architectures a universal build holds, one for each kind of Mac.
universal_archs=(arm64 x86_64)

mount=$(mktemp -d)
hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$1" >/dev/null
runner=
cleanup() {
  if [ -n "$runner" ]; then
    kill "$runner" 2>/dev/null || true
  fi
  hdiutil detach -quiet "$mount" || true
}
trap cleanup EXIT

apps=("$mount"/*.app)
app=${apps[0]}
echo "== macOS $(sw_vers -productVersion), $(basename "$app")"
# An app without a signature of its own will not start on Apple silicon.
codesign --verify --deep --strict "$app"
for binary in "$app/Contents/MacOS/"*; do
  archs=$(lipo -archs "$binary")
  echo "$(basename "$binary"): $archs"
  for arch in "${universal_archs[@]}"; do
    if [[ " $archs " != *" $arch "* ]]; then
      echo "$(basename "$binary") holds no $arch build, so it is no universal app"
      exit 1
    fi
  done
done

program=$(/usr/libexec/PlistBuddy -c "Print :CFBundleExecutable" "$app/Contents/Info.plist")
identifier=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Contents/Info.plist")
log_dir="$HOME/Library/Logs/$identifier"
out=$(mktemp)
"$app/Contents/MacOS/$program" >"$out" 2>&1 &
runner=$!

started=0
for _ in $(seq 1 "$start_wait_secs"); do
  if grep -qs "tracking engine started" "$log_dir"/*.log; then
    started=1
    break
  fi
  sleep 1
done

# Give the window and webview time to come up, then make sure nothing died.
sleep "$settle_secs"
alive=0
kill -0 "$runner" 2>/dev/null && alive=1

if [ "$started" -ne 1 ] || [ "$alive" -ne 1 ] || grep -qiE "panicked|crashed|segmentation" "$out"; then
  echo "smoke test FAILED (started=$started alive=$alive)"
  echo "--- app output"; tail -n "$log_tail_lines" "$out"
  echo "--- app log"; tail -n "$log_tail_lines" "$log_dir"/*.log 2>/dev/null || true
  exit 1
fi

echo "smoke test passed"
