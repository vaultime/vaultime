#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Screenshots of the UI with sample data, for reviewing design changes.
#
#   cd apps/desktop && VITE_MOCK_IPC=1 npx vite build --outDir dist-mock
#   npx vite preview --outDir dist-mock --port 4173 &
#   bash ../../scripts/ui-screenshots.sh <output-folder> [page ...]
#
# WIDTH and HEIGHT set the window, 1440 by 900 by default. The app's smallest
# window is 900 by 600. SCALE is the display scale, 1 by default. ROUND rounds
# the corners like a window, by that many page pixels, draws the window's
# border in the accent of the page, as Windows 11 does, and saves WebP instead
# of PNG, through frame-screenshots.py, which needs Pillow. PORT is the
# preview port, 4173 by default. Uses the Microsoft Edge that ships with
# Windows, in headless mode.
#
# The screenshots in assets/screenshots are taken with WIDTH=1600 HEIGHT=1000
# SCALE=2 ROUND=12 and made-up games: copy assets/mock-covers to
# dist-mock/covers and assets/mock-screenshots to dist-mock/shots after the
# build, then home, journal, stats and library/game-1, each with
# ?mock=fictional&ground=midnight&standin=0, copied there as library.webp (Home),
# journal.webp, stats.webp and game.webp.
set -euo pipefail

out=${1:?usage: ui-screenshots.sh <output-folder> [page ...]}
shift
pages=("$@")
if [ ${#pages[@]} -eq 0 ]; then
  pages=(library journal cloud settings library/game-1)
fi

edge="/c/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"
width=${WIDTH:-1440}
height=${HEIGHT:-900}
scale=${SCALE:-1}
round=${ROUND:-0}
port=${PORT:-4173}
# How long a page may render before the capture, in milliseconds.
render_budget_ms=4000
mkdir -p "$out"
out=$(cd "$out" && pwd)
out_win=$(cygpath -w "$out" 2>/dev/null || echo "$out")
python=$(command -v python3 || command -v python)

for page in "${pages[@]}"; do
  name=$(echo "$page" | tr '/?=&' '----')
  url="http://localhost:$port/$page"
  if [ "$round" != 0 ]; then
    # The border's switch goes before an anchor.
    path=${page%%#*}
    anchor=${page#"$path"}
    case "$path" in
      *\?*) path="$path&frame=$round" ;;
      *) path="$path?frame=$round" ;;
    esac
    url="http://localhost:$port/$path$anchor"
  fi
  "$edge" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor="$scale" \
    --window-size="$width,$height" --virtual-time-budget="$render_budget_ms" \
    --screenshot="$out_win\\$name.png" "$url" >/dev/null 2>&1
  if [ "$round" != 0 ]; then
    "$python" "$(dirname "$0")/frame-screenshots.py" "$(awk "BEGIN { print $round * $scale }")" "$out/$name.png"
  else
    echo "$out/$name.png"
  fi
done
