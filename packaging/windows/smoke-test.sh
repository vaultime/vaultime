#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs Vaultime from its setup without a window and checks that the app
# starts, migrates its database, starts tracking and keeps running. Meant for
# a CI runner, as it installs for the runner's account. Runs in Git Bash.
#
#   smoke-test.sh <setup.exe>
set -euo pipefail

# How long the app gets to start tracking, and then to show its window, in seconds.
start_wait_secs=60
settle_secs=10
# Lines of output and log shown when the test fails.
log_tail_lines=40

local_app_data=$(cygpath -u "$LOCALAPPDATA")
echo "== $(basename "$1")"
# The setup installs for the current user, into the folder named after the
# product. Git Bash would read /S as a path.
MSYS_NO_PATHCONV=1 "$1" /S
app="$local_app_data/Vaultime/vaultime.exe"
[ -f "$app" ] || { echo "the setup left no app at $app"; exit 1; }

log_dir="$local_app_data/com.vaultime.app/logs"
out=$(mktemp)
"$app" >"$out" 2>&1 &
runner=$!
trap 'kill "$runner" 2>/dev/null || true' EXIT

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

if [ "$started" -ne 1 ] || [ "$alive" -ne 1 ] || grep -qiE "panicked|crashed" "$out"; then
  echo "smoke test FAILED (started=$started alive=$alive)"
  echo "--- app output"; tail -n "$log_tail_lines" "$out"
  echo "--- app log"; tail -n "$log_tail_lines" "$log_dir"/*.log 2>/dev/null || true
  exit 1
fi

echo "smoke test passed"
