#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs the Linux CI checks for both Rust crates inside the container.
set -uo pipefail
status=0

run() {
  echo "== $*"
  "$@" || status=1
}

mkdir -p /src/apps/desktop/dist

cd /src/apps/desktop/src-tauri || exit 1
rustup toolchain install >/dev/null
run cargo fmt --check
run cargo clippy --locked --all-targets -q -- -D warnings
run cargo test --locked -q
# The tests that start X servers and an X session manager of their own.
run cargo test --locked -q -- --ignored platform::gamescope::tests game_mode::runner::tests platform::session_end::xsmp::tests

cd /src/apps/api || exit 1
run cargo fmt --check
# The database tests are linted here and run by scripts/api-tests.sh.
run cargo clippy --locked --all-targets --features db-tests -q -- -D warnings
run cargo test --locked -q

if [ "$status" -eq 0 ]; then echo "Linux checks passed"; else echo "Linux checks FAILED"; fi
exit "$status"
