#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds the Android app in Docker, useful when developing on Windows, where
# the Tauri CLI would need Developer Mode. The APKs land in dist-android/.
#
#   scripts/android-build.sh              for phones (aarch64)
#   scripts/android-build.sh x86_64       for the emulator
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && { pwd -W 2>/dev/null || pwd; })"
out="$repo/dist-android"
targets=("${@:-aarch64}")
export MSYS_NO_PATHCONV=1

docker build -q -t vaultime-android-build "$repo/packaging/android" >/dev/null
mkdir -p "$out"

# The sources are copied into the container so the Windows node_modules and
# build folders stay untouched. Gradle and cargo keep their caches in volumes.
# The build scripts of tauri, wry and the app write the files listed in kept
# and build again when most of them change, so they keep their times from the
# last build, and the build Gradle asks for after the first finds nothing to
# do. A build that runs no script still has them, like the keep rules without
# which R8 strips what the core calls.
docker run --rm \
  --mount "type=bind,source=$repo,target=/src,readonly" \
  --mount "type=bind,source=$out,target=/out" \
  -v vaultime-android-target:/build/apps/desktop/src-tauri/target \
  -v vaultime-android-kept:/kept \
  -v vaultime-android-registry:/opt/cargo/registry \
  -v vaultime-android-rustup:/opt/rustup \
  -v vaultime-android-npm:/root/.npm \
  -v vaultime-android-gradle:/root/.gradle \
  -v vaultime-android-debug-key:/root/.android \
  vaultime-android-build bash -c '
    set -euo pipefail
    tar -C /src --exclude=node_modules --exclude=target --exclude=dist --exclude="dist-*" \
      --exclude=.git --exclude=art-drafts --exclude=research \
      --exclude=apps/desktop/src-tauri/gen/android/app/build \
      --exclude=apps/desktop/src-tauri/gen/android/.gradle -cf - . | tar -C /build -xf -
    gen=/build/apps/desktop/src-tauri/gen/android
    kept="tauri.settings.gradle app/tauri.build.gradle.kts app/proguard-tauri.pro app/src/main/java/org/vaultime/app/generated"
    # Only a full set goes back. Without one the build scripts run and write
    # it all anew, which a set kept by an older list needs.
    if (cd /kept && ls -d $kept >/dev/null 2>&1); then cp -a /kept/. "$gen/"; fi
    if ! bash /build/packaging/android/build.sh "$@" >/tmp/android-build.log 2>&1; then
      tail -n 60 /tmp/android-build.log
      exit 1
    fi
    (cd "$gen" && cp -a --parents $kept /kept/)
    rm -f /out/*.apk
    find /build/apps/desktop/src-tauri/gen/android/app/build/outputs/apk -name "*.apk" -exec cp {} /out/ \;
  ' android-build "${targets[@]}"

ls -l "$out"/*.apk
