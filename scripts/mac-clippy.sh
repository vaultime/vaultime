#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs clippy on the desktop core for macOS on Windows or Linux, so the code
# behind cfg(target_os = "macos") compiles and passes the lints before CI's
# Mac runner links it and runs its tests. A check links nothing, so DOCS_RS
# skips the one Objective-C file of the build, and a stand-in takes the
# place of the C compiler for the build scripts of SQLite and aws-lc.
# Arguments go to cargo, like -q. The output stays in the core's target.
set -euo pipefail

target=aarch64-apple-darwin
repo="$(cd "$(dirname "$0")/.." && pwd)"
core="$repo/apps/desktop/src-tauri"
out="$core/target/mac-clippy"

cd "$repo"
# Read whole first, as grep -q stops reading at its first match and
# pipefail would count the cut-off rustup as a miss.
installed=$(rustup target list --installed)
if ! grep -qx "$target" <<<"$installed"; then
  echo "adding the Rust target $target"
  rustup target add "$target"
fi

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) tool="$out/stand-in-cc.exe" ;;
  *) tool="$out/stand-in-cc" ;;
esac
stand_in="$repo/scripts/mac-clippy/stand-in-cc.rs"
if [ ! -x "$tool" ] || [ "$stand_in" -nt "$tool" ]; then
  mkdir -p "$out"
  rustc --edition 2024 -O -o "$tool" "$stand_in"
fi

cd "$core"
DOCS_RS=1 \
  CC_aarch64_apple_darwin="$tool" \
  CXX_aarch64_apple_darwin="$tool" \
  AR_aarch64_apple_darwin="$tool" \
  CARGO_TARGET_DIR="$out" \
  cargo clippy --locked --target "$target" --all-targets "$@" -- -D warnings
