// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { hexToOklch, maxSrgbChroma, oklchToHex, type Oklch } from "@/lib/color";
import { ACCENT_GREY_MAX_CHROMA, ACCENT_LEVELS, ACCENT_MIN_CHROMA, NO_GAME_ACCENT } from "@/lib/constants";
import { ACCENT_SWATCH_IDS, GROUND_IDS, themeTokens, type ThemeMode } from "@/lib/theme";
import { contrastRatio } from "@/test/contrast";
import { BLANK_DAY, DAY_NUMBER_BACKING, HEAT_FILLS } from "./heat-levels";

const MODES: ThemeMode[] = ["dark", "light"];
/** Steps around the hue circle for picked colors and the colors of games. */
const HUE_STEP_DEG = 10;
/** Small text needs this much contrast. */
const SMALL_TEXT_MIN_CONTRAST = 4.5;

/** The swatches, the grey of no game, a picked grey and picked colors around the hue circle, weak and strong. */
const ACCENTS = [
  ...ACCENT_SWATCH_IDS,
  NO_GAME_ACCENT,
  oklchToHex({ lightness: 0.5, chroma: ACCENT_GREY_MAX_CHROMA / 2, hue: 120 }),
  ...Array.from({ length: 360 / HUE_STEP_DEG }, (_, step) => step * HUE_STEP_DEG).flatMap((hue) =>
    [ACCENT_MIN_CHROMA, maxSrgbChroma(ACCENT_LEVELS.dark.lightness, hue)].map((chroma) =>
      oklchToHex({ lightness: ACCENT_LEVELS.dark.lightness, chroma, hue }),
    ),
  ),
];

/** Parses `oklch(l c h)`. */
function parse(color: string): Oklch {
  const [lightness, chroma, hue] = color.slice("oklch(".length, -1).split(" ").map(Number);
  return { lightness, chroma, hue };
}

/** The token and share of a class like `bg-accent/35`, from the classes of `classes` with `prefix`. */
function layer(classes: string, prefix: "bg" | "text"): { token: string; alpha: number } {
  const match = classes
    .split(" ")
    .map((name) => new RegExp(`^${prefix}-([a-z-]+?)(?:/(\\d+))?$`).exec(name))
    .find((found) => found !== null);
  if (!match) throw new Error(`no ${prefix} class in ${classes}`);
  return { token: `--${match[1]}`, alpha: match[2] ? Number(match[2]) / 100 : 1 };
}

/** `top` at `alpha` over `under`, blended in sRGB as the page draws it. */
function over(top: Oklch, alpha: number, under: Oklch): Oklch {
  const [upper, lower] = [oklchToHex(top), oklchToHex(under)];
  const channel = (hex: string, at: number) => parseInt(hex.slice(at, at + 2), 16);
  const mixed = [1, 3, 5]
    .map((at) => Math.round(channel(upper, at) * alpha + channel(lower, at) * (1 - alpha)))
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
  return hexToOklch(`#${mixed}`)!;
}

describe("day numbers", () => {
  it.each(MODES)("readable on every level in %s", (mode) => {
    // The calendar lies on the panel, the ink, or on a surface, as the theme's text does.
    let worst = Infinity;
    for (const ground of GROUND_IDS) {
      for (const accent of ACCENTS) {
        for (const contrast of [0, 1]) {
          const tokens = themeTokens(mode, ground, accent, contrast);
          const color = (token: string) => parse(tokens[token]);
          for (const field of ["--ink", "--surface"]) {
            const paint = ({ token, alpha }: { token: string; alpha: number }, under: Oklch) =>
              over(color(token), alpha, under);
            for (const fill of HEAT_FILLS) {
              const backing = paint(layer(DAY_NUMBER_BACKING, "bg"), paint(layer(fill, "bg"), color(field)));
              worst = Math.min(worst, contrastRatio(color(layer(DAY_NUMBER_BACKING, "text").token), backing));
            }
            const blank = paint(layer(BLANK_DAY, "bg"), color(field));
            worst = Math.min(worst, contrastRatio(color(layer(BLANK_DAY, "text").token), blank));
          }
        }
      }
    }
    expect(worst).toBeGreaterThanOrEqual(SMALL_TEXT_MIN_CONTRAST);
  });

  it("reads the classes it weighs", () => {
    expect(layer("rounded-sm bg-ink/75 text-soft", "bg")).toEqual({ token: "--ink", alpha: 0.75 });
    expect(layer("rounded-sm bg-ink/75 text-soft", "text")).toEqual({ token: "--soft", alpha: 1 });
    expect(layer("bg-raised", "bg")).toEqual({ token: "--raised", alpha: 1 });
  });
});
