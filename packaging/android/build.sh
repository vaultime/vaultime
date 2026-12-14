#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds the Android app as one APK for every target named, like aarch64 for
# phones or x86_64 for the emulator, and for more than one target an APK of
# each beside it, which is smaller, then runs its Kotlin tests in
# app/src/test. Needs JAVA_HOME, ANDROID_HOME and
# NDK_HOME. Runs in the build image of scripts/android-build.sh and in CI.
# The last line names the APK for all targets, the lines before it the one of
# each target, as app-arm64-release.apk. With --play it builds the app bundle
# for Google Play instead, with the core's google-play feature, and its one
# line names the bundle. Release builds are signed with the key at
# VAULTIME_ANDROID_KEYSTORE, whose password is in
# VAULTIME_ANDROID_KEYSTORE_PASSWORD, and with the debug key without it, so
# test builds install.
#
#   packaging/android/build.sh x86_64
#   packaging/android/build.sh --play aarch64 x86_64
set -euo pipefail

play=false
if [ "${1:-}" = "--play" ]; then
  play=true
  shift
fi
if [ "$#" -eq 0 ]; then
  echo "usage: build.sh [--play] <target> ..." >&2
  exit 1
fi
for name in JAVA_HOME ANDROID_HOME NDK_HOME; do
  test -d "${!name:-}" || { echo "$name is not a folder" >&2; exit 1; }
done

repo="$(cd "$(dirname "$0")/../.." && pwd)"

rust_target() {
  case "$1" in
    aarch64) echo aarch64-linux-android ;;
    armv7) echo armv7-linux-androideabi ;;
    i686) echo i686-linux-android ;;
    x86_64) echo x86_64-linux-android ;;
    *) echo "unknown target $1" >&2; exit 1 ;;
  esac
}

cd "$repo/apps/desktop/src-tauri"
rustup toolchain install >/dev/null
for target in "$@"; do
  rustup target add "$(rust_target "$target")" >/dev/null
done

cd "$repo/apps/desktop"
test -d node_modules || npm ci --no-audit --no-fund >/dev/null
if "$play"; then
  # Google Play makes the APK of each phone from the bundle itself.
  npx tauri android build --ci --aab --features google-play --target "$@"
else
  # Gradle packs the APK of each target in the same run, as a second run of
  # Tauri would build the pages again and with them the Rust of every target.
  if [ "$#" -gt 1 ]; then
    export ORG_GRADLE_PROJECT_vaultimeApkPerTarget=true
  fi
  npx tauri android build --ci --apk --target "$@"
fi
# The Kotlin tests, of what needs no phone.
(cd src-tauri/gen/android && ./gradlew --console=plain --quiet testUniversalDebugUnitTest)

outputs="$PWD/src-tauri/gen/android/app/build/outputs"
if "$play"; then
  find "$outputs/bundle" -name "*.aab" -print
  exit 0
fi
find "$outputs/apk" -name "*.apk" ! -path "$outputs/apk/universal/*" -print
find "$outputs/apk/universal" -name "*.apk" -print
