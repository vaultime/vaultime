#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs the Linux CI checks locally in Docker, useful when developing on Windows.
# Build output and the cargo registry live in Docker volumes, so reruns are fast.
# The build output has a volume for each worktree, see docker-worktree.sh.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && { pwd -W 2>/dev/null || pwd; })"
# shellcheck source=scripts/docker-worktree.sh
. "$(dirname "$0")/docker-worktree.sh"
tag=$(worktree_tag "$repo")

image=$(docker build -q -t vaultime-linux-check "$repo/scripts/linux-check")

MSYS_NO_PATHCONV=1 docker run --rm \
  --mount "type=bind,source=$repo,target=/src" \
  -e CARGO_TARGET_DIR=/target \
  -v "vaultime-linux-target-$tag:/target" \
  -v vaultime-linux-registry:/opt/cargo/registry \
  -v vaultime-linux-toolchains:/opt/rustup \
  "$image" bash /usr/local/bin/check.sh
