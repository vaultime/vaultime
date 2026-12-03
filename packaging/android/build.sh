#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds the Android app as one APK for every target named, like aarch64 for
# phones or x86_64 for the emulator, and for more than one target an APK of
# each beside it, which is smaller, then runs its Kotlin tests in
# app/src/test. Needs JAVA_HOME, ANDROID_HOME and
# NDK_HOME. Runs in the build image of scripts/android-build.sh and in CI.
# The last line names the APK for all targets, the lines before it the one of
# each target, as app-arm64-release.apk. Release builds are signed with the key at
# VAULTIME_ANDROID_KEYSTORE, whose password is in
# VAULTIME_ANDROID_KEYSTORE_PASSWORD, and with the debug key without it, so
# test builds install.
#
#   packaging/android/build.sh x86_64
set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "usage: build.sh <target> ..." >&2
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
# Gradle packs the APK of each target in the same run, as a second run of
# Tauri would build the pages again and with them the Rust of every target.
if [ "$#" -gt 1 ]; then
  export ORG_GRADLE_PROJECT_vaultimeApkPerTarget=true
fi
npx tauri android build --ci --apk --target "$@"
# The Kotlin tests, of what needs no phone.
(cd src-tauri/gen/android && ./gradlew --console=plain --quiet testUniversalDebugUnitTest)

apks="$PWD/src-tauri/gen/android/app/build/outputs/apk"
find "$apks" -name "*.apk" ! -path "$apks/universal/*" -print
find "$apks/universal" -name "*.apk" -print
