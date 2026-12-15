#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds the Linux bundles on Ubuntu 22.04 in Docker, then installs and starts
# them on several distros. Output lands in dist-linux/.
#
#   scripts/linux-package.sh            build and test
#   scripts/linux-package.sh --test     only test the bundles in dist-linux/
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && { pwd -W 2>/dev/null || pwd; })"
out="$repo/dist-linux"
export MSYS_NO_PATHCONV=1
# The build output has a volume for each worktree, see docker-worktree.sh.
# shellcheck source=scripts/docker-worktree.sh
. "$(dirname "$0")/docker-worktree.sh"
tag=$(worktree_tag "$repo")

if [ "${1:-}" != "--test" ]; then
  image=$(docker build -q -t vaultime-linux-build "$repo/packaging/linux")
  mkdir -p "$out"
  # What git ignores stays out of the copy, as a fresh checkout lacks it too.
  ignored=$(git -c core.quotepath=off -C "$repo" ls-files --others --ignored --exclude-standard --directory)

  # The sources are copied into the container so the Windows node_modules and
  # target folders stay untouched.
  docker run --rm \
    --mount "type=bind,source=$repo,target=/src,readonly" \
    --mount "type=bind,source=$out,target=/out" \
    -v "vaultime-linux-bundle-target-$tag:/build/apps/desktop/src-tauri/target" \
    -v vaultime-linux-registry:/opt/cargo/registry \
    -v vaultime-linux-npm:/root/.npm \
    -v vaultime-linux-bundle-rustup:/opt/rustup \
    -e IGNORED="$ignored" \
    "$image" bash -c '
      set -euo pipefail
      printf "%s\n" "$IGNORED" | sed "/^$/d; s#^#./#; s#/\$##" > /tmp/ignored
      tar -C /src --anchored --no-wildcards --exclude=./.git --exclude-from=/tmp/ignored \
        -cf - . | tar -C /build -xf -
      cd /build/apps/desktop/src-tauri && rustup toolchain install >/dev/null
      cd /build/apps/desktop && npm ci --no-audit --no-fund >/dev/null
      # Bundles of earlier versions stay in the cached target folder otherwise.
      rm -rf src-tauri/target/release/bundle
      if ! npx tauri build >/tmp/tauri-build.log 2>&1; then
        tail -n 60 /tmp/tauri-build.log
        exit 1
      fi
      grep -E "Finished|warning: unused" /tmp/tauri-build.log || true
      rm -f /out/*
      cp src-tauri/target/release/bundle/deb/*.deb \
         src-tauri/target/release/bundle/rpm/*.rpm \
         src-tauri/target/release/bundle/appimage/*.AppImage /out/
    '
fi

deb=$(cd "$out" && ls -- *.deb)
rpm=$(cd "$out" && ls -- *.rpm)
appimage=$(cd "$out" && ls -- *.AppImage)
status=0

# Starts the package $2 on the image $1, with the other arguments for docker.
smoke() {
  docker run --rm "${@:3}" \
    --mount "type=bind,source=$out,target=/pkg,readonly" \
    --mount "type=bind,source=$repo/packaging/linux/smoke-test.sh,target=/smoke-test.sh,readonly" \
    "$1" bash /smoke-test.sh "/pkg/$2" || status=1
}

# The AppImage mounts itself through FUSE as on a desktop, so the check
# sees its mount end at the logout while Vaultime quits from its copy.
fuse=(--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined)

smoke debian:12 "$deb"
smoke ubuntu:24.04 "$deb"
smoke fedora:latest "$rpm"
smoke archlinux:latest "$appimage" "${fuse[@]}"
smoke opensuse/tumbleweed "$appimage" "${fuse[@]}"

if [ "$status" -eq 0 ]; then echo "all Linux packages passed"; else echo "Linux package checks FAILED"; fi
exit "$status"
