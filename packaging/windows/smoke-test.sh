#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs Vaultime from its NSIS setup or its MSI without a window and
# checks that the app starts, migrates its database, starts tracking and
# keeps running. Meant for a CI runner, as it installs for the runner's
# account, the MSI for the whole machine. Runs in Git Bash.
#
#   smoke-test.sh <setup.exe | installer.msi>
set -euo pipefail

# How long the app gets to start tracking, and then to show its window, in seconds.
start_wait_secs=60
settle_secs=10
# Lines of output and log shown when the test fails.
log_tail_lines=40
# The registry key both installers note their folder in, the MSI as InstallDir.
install_key='HKCU\Software\Vaultime\Vaultime'

installer=${1:?usage: smoke-test.sh <setup.exe | installer.msi>}
local_app_data=$(cygpath -u "$LOCALAPPDATA")
echo "== $(basename "$installer")"
# Git Bash would read the switches as paths.
case $installer in
  *.msi)
    install_log=$(mktemp)
    if ! MSYS_NO_PATHCONV=1 msiexec /i "$(cygpath -w "$installer")" /qn /norestart '/l*v' "$(cygpath -w "$install_log")"; then
      echo "the MSI did not install"
      # msiexec writes its log in UTF-16.
      tr -d '\0' <"$install_log" | tail -n "$log_tail_lines"
      exit 1
    fi
    noted=$(MSYS_NO_PATHCONV=1 reg query "$install_key" /v InstallDir 2>&1) || noted=""
    folder=$(tr -d '\r' <<<"$noted" | sed -nE 's/^ +InstallDir +REG_SZ +//p')
    [ -n "$folder" ] || { echo "the MSI noted no folder under $install_key"; exit 1; }
    app="$(cygpath -u "$folder")/vaultime.exe"
    ;;
  *.exe)
    # The setup installs for the current user, into the folder named after
    # the product.
    MSYS_NO_PATHCONV=1 "$installer" /S
    app="$local_app_data/Vaultime/vaultime.exe"
    ;;
  *)
    echo "expected a setup.exe or an .msi"
    exit 1
    ;;
esac
[ -f "$app" ] || { echo "the installer left no app at $app"; exit 1; }
echo "installed at $app"

log_dir="$local_app_data/com.vaultime.app/logs"
# A run before this one logged the same line, so only a new one counts.
logged() {
  cat "$log_dir"/*.log 2>/dev/null | grep -c "tracking engine started" || true
}
seen=$(logged)
out=$(mktemp)
"$app" >"$out" 2>&1 &
runner=$!
winpid=$(cat "/proc/$runner/winpid")
# Ends the app with its WebView, so a run after this one starts the app anew
# instead of handing over to this one, as a second instance does.
stop_app() {
  taskkill //F //T //PID "$winpid" >/dev/null 2>&1 || true
  wait "$runner" 2>/dev/null || true
}
trap stop_app EXIT

started=0
for _ in $(seq 1 "$start_wait_secs"); do
  if [ "$(logged)" -gt "$seen" ]; then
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
