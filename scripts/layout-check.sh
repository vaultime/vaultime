#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Layout checks of every page with the sample data, in the engine each
# platform ships: Edge on Windows for WebView2, and WebKit and Chromium on
# Linux for WebKitGTK and Android's WebView. On Windows the
# Linux passes run in the Linux image of the same Playwright, through Docker.
#
#   bash scripts/layout-check.sh [build | windows | linux] [playwright arguments]
#
# Without a first word it builds the sample UI and runs every pass this PC
# can. CI runs build, then windows or linux. Arguments after the word go to
# Playwright, like -g journal or --project=android. The reports land in
# apps/desktop/layout-report/windows and /linux.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root/apps/desktop"

build() {
  VITE_MOCK_IPC=1 npx vite build --outDir dist-mock --logLevel warn
  TAURI_ENV_PLATFORM=android VITE_MOCK_IPC=1 npx vite build --outDir dist-mock-phone --logLevel warn
  # The made-up covers and screenshots the sample library shows, and the
  # notices of Settings, About, which only a Tauri run writes otherwise.
  for dist in dist-mock dist-mock-phone; do
    mkdir -p "$dist/covers" "$dist/shots"
    cp "$root"/assets/mock-covers/* "$dist/covers/"
    cp "$root"/assets/mock-screenshots/* "$dist/shots/"
    node "$root/scripts/third-party-notices.mjs" --frontend "$dist/third-party-notices.txt" >/dev/null
  done
}

windows() {
  LAYOUT_RUN=windows npx playwright test "$@"
}

linux() {
  if [ "$(uname -s)" = Linux ]; then
    LAYOUT_RUN=linux npx playwright test "$@"
    return
  fi
  local version
  version=$(node -p "require('./node_modules/@playwright/test/package.json').version")
  MSYS_NO_PATHCONV=1 docker run --rm --ipc=host -e LAYOUT_RUN=linux \
    -v "$(cygpath -w "$root" 2>/dev/null || echo "$root"):/work" -w /work/apps/desktop \
    "mcr.microsoft.com/playwright:v$version-noble" \
    node node_modules/@playwright/test/cli.js test "$@"
}

case "${1:-}" in
  build) build ;;
  windows) shift && windows "$@" ;;
  linux) shift && linux "$@" ;;
  *)
    build
    status=0
    case "$(uname -s)" in
      MINGW* | MSYS* | CYGWIN*)
        windows "$@" || status=$?
        if docker info >/dev/null 2>&1; then
          linux "$@" || status=$?
        else
          echo "Docker is not running, so the WebKit and Android passes were left out."
          status=1
        fi
        ;;
      Linux) linux "$@" || status=$? ;;
      *) echo "Edge and the Linux passes need Windows or Linux." && status=1 ;;
    esac
    exit "$status"
    ;;
esac
