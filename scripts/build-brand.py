#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later
"""Builds the Vaultime logo files.

The wordmark is converted to outlines from the bundled Mona Sans font, so the
files look the same everywhere, with or without the font installed.

    pip install fonttools brotli uharfbuzz
    python scripts/build-brand.py

Needs `npm ci` in apps/desktop first for the font file.

vaultime-avatar.png is vaultime-avatar.svg rendered at 1024 px with resvg, for
GitHub and other sites that round the corners of a square avatar themselves.

The app icons come from vaultime-icon-source.svg. From apps/desktop, run
`npx tauri icon ../../assets/vaultime-icon-source.svg -o <temp folder>` and copy
32x32.png, 128x128.png, 128x128@2x.png, icon.png and icon.ico into
src-tauri/icons. The favicon of docs/site is tile_svg(64).

The icon of a Mac comes from vaultime-icon-macos.svg, the tile on Apple's grid
for app icons, as macOS 26 shrinks an icon of another shape onto a grey plate.
Run `npx tauri icon` the same way on it and copy only icon.icns.

The Android launcher icon is adaptive: launchers draw the mark of
vaultime-icon-foreground.svg on GRAPHITE and cut it to their own shape. Run
`npx tauri icon` the same way on vaultime-icon-foreground.svg and copy its
android/mipmap-*/ic_launcher_foreground.png, and from the run on
vaultime-icon-source.svg android/mipmap-*/ic_launcher.png and
ic_launcher_round.png, into src-tauri/gen/android/app/src/main/res.

The app draws the tray icon from vaultime-icon-accent.svg, its frame and
hands in the accent in use instead of the placeholder violet, like the logo in
the app. In the menu bar of a Mac it draws vaultime-menu-bar.svg instead, the
mark alone in one color, as a template image that macOS colors like the bar.
"""

import io
from pathlib import Path

import uharfbuzz as hb
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parent.parent
FONT = ROOT / "apps/desktop/node_modules/@fontsource-variable/mona-sans/files/mona-sans-latin-standard-normal.woff2"
ASSETS = ROOT / "assets"

# The logo as the app shows it where no game lends it a color: frame, hands
# and wordmark in the grey accent of lib/theme.ts, the pivot in the text color
# in a gap that shows the ground, and icons on a graphite tile. The first pair
# is dark mode, the second light.
GRAPHITE = "#17181A"
GREY = "#D1D1D1"
NEUTRAL_LIGHT = "#F1F2F2"
GREY_ON_LIGHT = "#2E2E2E"
TEXT_ON_LIGHT = "#151618"
# Puts the corners of the frame inside the circle of 66 of the 108 dp of an
# adaptive icon, which every launcher shape keeps.
ADAPTIVE_MARGIN = 0.245
# Apple's grid for the icon of a Mac app: a rounded square of 824 in a
# canvas of 1024, its corners at a radius of 185.4, and the frame of the mark
# a tenth of the tile from its edges.
MAC_ICON_CANVAS = 1024
MAC_ICON_SIDE = 824
MAC_ICON_RADIUS = 185.4
MAC_MARK_MARGIN = 0.1
# The app swaps this color for the accent in use when it draws its icons.
ACCENT_PLACEHOLDER = "#9D7CFF"

# The mark on a 64 unit grid: a rounded vault frame and clock hands at five
# past eleven, which form a V, pivoting at the center of the dial.
# The tick at six o'clock keeps it reading as a dial, not a checkbox.
FRAME = (7, 7, 50, 50, 15)
FRAME_WIDTH = 3.5
HANDS = "M25.5 21.3L32 32.5L41 17"
TICK = "M32 44.5v3.5"
PIVOT = (32, 32.5, 3.4)
# The ring around the pivot cut out of the hands, so the pivot stands apart
# from them even where the accent is a grey close to the text color.
PIVOT_GAP = 1.6

# The lockup follows the logo in the app, components/brand/Logo.tsx.
LOGO_MARK_PX = 28
LOGO_TYPE_PX = 25
LOGO_GAP_PX = 10
LOGO_FRAME_WIDTH = 4.5
LOGO_HAND_WIDTH = 6.5
LOGO_PIVOT_RADIUS = 3.4

# The menu bar of a Mac is 22 points high, and its glyphs take about 16.
MENU_BAR_HEIGHT_PT = 22
MENU_BAR_GLYPH_PT = 16


def mark(ink, pivot, frame_width=FRAME_WIDTH, hand_width=5.5, pivot_radius=PIVOT[2]):
    x, y, w, h, r = FRAME
    cx, cy, _ = PIVOT
    return (
        '<mask id="pivot-gap" maskUnits="userSpaceOnUse" x="0" y="0" width="64" height="64">'
        '<rect width="64" height="64" fill="#fff"/>'
        f'<circle cx="{cx}" cy="{cy}" r="{pivot_radius + PIVOT_GAP:g}" fill="#000"/>'
        "</mask>"
        '<g mask="url(#pivot-gap)">'
        f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" fill="none" stroke="{ink}" stroke-width="{frame_width}"/>'
        f'<path d="{HANDS}" fill="none" stroke="{ink}" stroke-width="{hand_width}" stroke-linecap="round" stroke-linejoin="round"/>'
        f'<path d="{TICK}" fill="none" stroke="{ink}" stroke-width="{frame_width}" stroke-linecap="round"/>'
        "</g>"
        f'<circle cx="{cx}" cy="{cy}" r="{pivot_radius}" fill="{pivot}"/>'
    )


def framed(size, margin, frame_width=FRAME_WIDTH):
    """Scale and offset that put the outer edge of the frame `margin` of the size from each edge."""
    x, _, w, _, _ = FRAME
    scale = size * (1 - 2 * margin) / (w + frame_width)
    offset = size * margin - (x - frame_width / 2) * scale
    return scale, offset


def tile_svg(size, margin=0.06, rounded=True, ink=GREY, pivot=NEUTRAL_LIGHT, tile=GRAPHITE):
    """The mark on a square tile. Rounded tile corners follow the curve of the
    frame, so the margin stays even all the way around."""
    scale, offset = framed(size, margin)
    radius = (FRAME[4] + FRAME_WIDTH / 2) * scale + size * margin if rounded else 0
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">'
        f'<rect width="{size}" height="{size}" rx="{radius:.1f}" fill="{tile}"/>'
        f'<g transform="translate({offset:.1f} {offset:.1f}) scale({scale:.4f})">{mark(ink, pivot)}</g>'
        "</svg>\n"
    )


def mac_icon_svg():
    """The mark on a graphite tile on Apple's grid for the icon of a Mac app."""
    inset = (MAC_ICON_CANVAS - MAC_ICON_SIDE) / 2
    scale, offset = framed(MAC_ICON_SIDE, MAC_MARK_MARGIN)
    size = MAC_ICON_CANVAS
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">'
        f'<rect x="{inset:g}" y="{inset:g}" width="{MAC_ICON_SIDE}" height="{MAC_ICON_SIDE}" rx="{MAC_ICON_RADIUS}" fill="{GRAPHITE}"/>'
        f'<g transform="translate({inset + offset:.1f} {inset + offset:.1f}) scale({scale:.4f})">{mark(GREY, NEUTRAL_LIGHT)}</g>'
        "</svg>\n"
    )


def foreground_svg(size, margin=ADAPTIVE_MARGIN):
    """The mark alone, for the foreground of an adaptive icon."""
    scale, offset = framed(size, margin)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">'
        f'<g transform="translate({offset:.1f} {offset:.1f}) scale({scale:.4f})">{mark(GREY, NEUTRAL_LIGHT)}</g>'
        "</svg>\n"
    )


def menu_bar_svg(size):
    """The mark alone in one color with the strokes of Logo.tsx, as small
    sizes need, its frame as high as a glyph of the menu bar."""
    margin = (1 - MENU_BAR_GLYPH_PT / MENU_BAR_HEIGHT_PT) / 2
    scale, offset = framed(size, margin, LOGO_FRAME_WIDTH)
    drawn = mark("#000000", "#000000", LOGO_FRAME_WIDTH, LOGO_HAND_WIDTH, LOGO_PIVOT_RADIUS)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">'
        f'<g transform="translate({offset:.1f} {offset:.1f}) scale({scale:.4f})">{drawn}</g>'
        "</svg>\n"
    )


def wordmark_outline(text="Vaultime", tracking=-0.03):
    """The wordmark as in the app: Mona Sans bold at full width."""
    variable = TTFont(FONT)
    font = instantiateVariableFont(variable, {"wght": 700, "wdth": 125})
    font.flavor = None
    data = io.BytesIO()
    font.save(data)

    hb_font = hb.Font(hb.Face(hb.Blob(data.getvalue())))
    buf = hb.Buffer()
    buf.add_str(text)
    buf.guess_segment_properties()
    hb.shape(hb_font, buf, {"kern": True, "liga": True})

    upm = font["head"].unitsPerEm
    glyphs = font.getGlyphSet()
    order = font.getGlyphOrder()
    path_pen = SVGPathPen(glyphs)
    bounds_pen = BoundsPen(glyphs)
    x = 0
    for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
        glyph = glyphs[order[info.codepoint]]
        transform = (1, 0, 0, -1, x + pos.x_offset, -pos.y_offset)
        glyph.draw(TransformPen(path_pen, transform))
        glyph.draw(TransformPen(bounds_pen, transform))
        x += pos.x_advance + tracking * upm
    return path_pen.getCommands(), bounds_pen.bounds, upm


def lockup_svg(ink, pivot):
    """The mark and the wordmark as the logo in the app draws them: a 28 px
    mark beside 25 px type, 10 px apart, with the strokes of Logo.tsx, both
    centered on the middle of the letters."""
    path, (x0, y0, x1, y1), upm = wordmark_outline()
    em = upm / LOGO_TYPE_PX
    text_height = y1 - y0
    size = LOGO_MARK_PX * em
    gap = LOGO_GAP_PX * em
    height = max(size, text_height)
    scale, offset = framed(size, 0, LOGO_FRAME_WIDTH)
    mark_y = offset + (height - size) / 2
    text_x = size + gap - x0
    text_y = (height - text_height) / 2 - y0
    width = size + gap + (x1 - x0)
    drawn = mark(ink, pivot, LOGO_FRAME_WIDTH, LOGO_HAND_WIDTH, LOGO_PIVOT_RADIUS)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0f} {height:.0f}" width="{width / 8:.0f}" height="{height / 8:.0f}">'
        f'<g transform="translate({offset:.1f} {mark_y:.1f}) scale({scale:.4f})">{drawn}</g>'
        f'<path transform="translate({text_x:.1f} {text_y:.1f})" fill="{ink}" d="{path}"/>'
        "</svg>\n"
    )


def main():
    ASSETS.mkdir(exist_ok=True)
    (ASSETS / "vaultime-icon-source.svg").write_text(tile_svg(1024), encoding="utf8")
    (ASSETS / "vaultime-icon-macos.svg").write_text(mac_icon_svg(), encoding="utf8")
    (ASSETS / "vaultime-avatar.svg").write_text(tile_svg(1024, rounded=False), encoding="utf8")
    (ASSETS / "vaultime-icon-foreground.svg").write_text(foreground_svg(1024), encoding="utf8")
    (ASSETS / "vaultime-icon-accent.svg").write_text(tile_svg(1024, ink=ACCENT_PLACEHOLDER), encoding="utf8")
    (ASSETS / "vaultime-menu-bar.svg").write_text(menu_bar_svg(1024), encoding="utf8")
    (ASSETS / "vaultime-lockup-light.svg").write_text(lockup_svg(GREY, NEUTRAL_LIGHT), encoding="utf8")
    (ASSETS / "vaultime-lockup-dark.svg").write_text(lockup_svg(GREY_ON_LIGHT, TEXT_ON_LIGHT), encoding="utf8")
    print("wrote", ", ".join(sorted(p.name for p in ASSETS.glob("vaultime-*.svg"))))


if __name__ == "__main__":
    main()
