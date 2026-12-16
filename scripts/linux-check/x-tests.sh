#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs the core's ignored tests that start X servers and an X session
# manager of their own, which need Xvfb, dbus-daemon, libSM and libICE. CI
# and check.sh run them after cargo test. Arguments go to cargo, like -q.
#
#   bash scripts/linux-check/x-tests.sh [cargo test arguments]
set -euo pipefail

cd "$(dirname "$0")/../../apps/desktop/src-tauri"
cargo test --locked "$@" -- --ignored \
  platform::gamescope::tests \
  game_mode::runner::tests \
  platform::session_end::xsmp::tests
