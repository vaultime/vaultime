#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds the Android app in Docker, useful when developing on Windows, where
# the Tauri CLI would need Developer Mode. The APKs, or with --play the app
# bundle for Google Play, land in dist-android/, signed with the debug key.
#
#   scripts/android-build.sh              for phones (aarch64)
#   scripts/android-build.sh x86_64       for the emulator
#   scripts/android-build.sh aarch64 x86_64
#                                         as a release, one APK for both and
#                                         one of each, like app-arm64-release.apk
#   scripts/android-build.sh --play aarch64 x86_64
#                                         the bundle as a release builds it
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && { pwd -W 2>/dev/null || pwd; })"
out="$repo/dist-android"
play=()
if [ "${1:-}" = "--play" ]; then
  play=(--play)
  shift
fi
targets=("${@:-aarch64}")
export MSYS_NO_PATHCONV=1
# The build output and the files kept from it have volumes for each
# worktree, see docker-worktree.sh.
# shellcheck source=scripts/docker-worktree.sh
. "$(dirname "$0")/docker-worktree.sh"
tag=$(worktree_tag "$repo")

image=$(docker build -q -t vaultime-android-build "$repo/packaging/android")
mkdir -p "$out"
# What git ignores stays out of the copy, as a fresh checkout lacks it too.
ignored=$(git -c core.quotepath=off -C "$repo" ls-files --others --ignored --exclude-standard --directory)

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
  -v "vaultime-android-target-$tag:/build/apps/desktop/src-tauri/target" \
  -v "vaultime-android-kept-$tag:/kept" \
  -v vaultime-android-registry:/opt/cargo/registry \
  -v vaultime-android-rustup:/opt/rustup \
  -v vaultime-android-npm:/root/.npm \
  -v vaultime-android-gradle:/root/.gradle \
  -v vaultime-android-debug-key:/root/.android \
  -e IGNORED="$ignored" \
  "$image" bash -c '
    set -euo pipefail
    printf "%s\n" "$IGNORED" | sed "/^$/d; s#^#./#; s#/\$##" > /tmp/ignored
    tar -C /src --anchored --no-wildcards --exclude=./.git --exclude-from=/tmp/ignored \
      -cf - . | tar -C /build -xf -
    gen=/build/apps/desktop/src-tauri/gen/android
    kept="tauri.settings.gradle app/tauri.build.gradle.kts app/proguard-tauri.pro app/src/main/java/org/vaultime/app/generated"
    # Only a full set goes back, and only the listed paths, never what an
    # older list kept beside them, like the generated code of the package
    # the app had before. Without a full set the build scripts run and write
    # it all anew.
    if (cd /kept && ls -d $kept >/dev/null 2>&1); then (cd /kept && cp -a --parents $kept "$gen/"); fi
    if ! bash /build/packaging/android/build.sh "$@" >/tmp/android-build.log 2>&1; then
      tail -n 60 /tmp/android-build.log
      exit 1
    fi
    (cd "$gen" && cp -a --parents $kept /kept/)
    rm -f /out/*.apk /out/*.aab
    find "$gen/app/build/outputs" \( -name "*.apk" -o -name "*.aab" \) -exec cp {} /out/ \;
  ' android-build "${play[@]}" "${targets[@]}"

ls -l "$out"
