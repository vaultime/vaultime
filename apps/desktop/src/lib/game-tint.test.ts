// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { maxSrgbChroma } from "./color";
import {
  MARK_CHROMA_BOOST,
  MARK_LEVELS,
  MARK_MAX_CHROMA,
  MARK_MIN_CHROMA,
  MARK_MIN_HUE_GAP_DEG,
  MARK_TINTED_GREY_CHROMA,
  TINT_WASH_PERCENT,
} from "./constants";
import { lightnessOfPixels, markColors, tintForTitle, tintFromArt, tintWash, type ArtColor } from "./game-tint";

const distance = (a: number, b: number) => Math.min(Math.abs(a - b), 360 - Math.abs(a - b));

/** RGBA pixels from runs of `count` pixels in one color. */
function pixels(...runs: [count: number, red: number, green: number, blue: number, alpha?: number][]) {
  const data: number[] = [];
  for (const [count, red, green, blue, alpha = 255] of runs) {
    for (let i = 0; i < count; i += 1) data.push(red, green, blue, alpha);
  }
  return new Uint8ClampedArray(data);
}

/** Parses `oklch(l c h)`. */
function oklch(color: string) {
  const [lightness, chroma, hue] = color.slice("oklch(".length, -1).split(" ").map(Number);
  return { lightness, chroma, hue };
}

describe("tintForTitle", () => {
  it("same title, same colors", () => {
    expect(tintForTitle("Hades II")).toEqual(tintForTitle("Hades II"));
    expect(tintForTitle("Hades II").fill).not.toBe(tintForTitle("Celeste").fill);
    expect(tintForTitle("Celeste").wash).toMatch(/^oklch\(/);
    expect(tintForTitle("Celeste").colors).toHaveLength(1);
  });
});

describe("tintWash", () => {
  it("runs from field to wash", () => {
    // The wash is as see-through as headers are.
    const tint = tintForTitle("Celeste");
    const wash = tintWash(tint);
    expect(wash).toMatch(/^radial-gradient\(/);
    expect(wash).toContain(`color-mix(in oklab, ${tint.fill} var(--header-alpha), transparent) 0%`);
    expect(wash).toContain(`color-mix(in oklab, ${tint.wash} var(--header-alpha), transparent) ${TINT_WASH_PERCENT.washFrom}%`);
  });
});

describe("tintFromArt", () => {
  const fill = (tint: { fill: string }) => oklch(tint.fill.replace("var(--tint-fill)", "0.3"));

  it("keeps colorless art grey", () => {
    // Art without strong colors still carries its lightness.
    const tint = tintFromArt({ colors: [], strength: 0, lightness: 0.2 });
    expect(tint.colors).toEqual([]);
    expect(fill(tint).chroma).toBe(0);
    expect(tint.lightness).toBe(0.2);
  });

  it("takes hue of strongest color", () => {
    // Fainter art gives a less colorful fill.
    const colors = [
      { hue: 27, chroma: 0.1 },
      { hue: 264, chroma: 0.08 },
    ];
    const strong = tintFromArt({ colors, strength: 1.2, lightness: 0.5 });
    const faint = tintFromArt({ colors, strength: 0.2, lightness: 0.5 });
    expect(strong.colors).toEqual(colors);
    expect(fill(strong).hue).toBe(27);
    expect(fill(faint).chroma).toBeLessThan(fill(strong).chroma);
  });

  it("transparent art has no lightness", () => {
    // A tint from a title has no lightness either.
    expect(tintFromArt({ colors: [], strength: 0, lightness: null }).lightness).toBeUndefined();
    expect(tintForTitle("Celeste").lightness).toBeUndefined();
  });
});

describe("lightnessOfPixels", () => {
  it("measures lightness of opaque pixels", () => {
    expect(lightnessOfPixels(pixels([1024, 255, 255, 255]))).toBeCloseTo(1, 2);
    expect(lightnessOfPixels(pixels([512, 0, 0, 0], [512, 255, 255, 255]))).toBeCloseTo(0.5, 2);
    expect(lightnessOfPixels(pixels([512, 255, 255, 255], [512, 0, 0, 0, 0]))).toBeCloseTo(1, 2);
    expect(lightnessOfPixels(pixels([1024, 0, 0, 0, 0]))).toBeNull();
  });
});

describe("markColors", () => {
  const color = (palettes: ArtColor[][], taken: number[] = [], mode: "dark" | "light" = "dark") =>
    markColors(palettes, taken, mode).map((mark) => oklch(mark.color));

  it("grey art gets grey marks", () => {
    // Each grey mark takes its own lightness, silver first.
    const [first, second] = color([[], []]);
    expect(first.chroma).toBe(0);
    expect(second.chroma).toBe(0);
    expect(first.lightness).not.toBe(second.lightness);
  });

  it("keeps hue, adds some color", () => {
    const [red, green] = color([[{ hue: 27, chroma: 0.1 }], [{ hue: 145, chroma: 0.09 }]]);
    expect(red.hue).toBe(27);
    expect(red.chroma).toBeCloseTo(0.1 * MARK_CHROMA_BOOST, 3);
    expect(green.hue).toBe(145);
    expect(green.chroma).toBeCloseTo(0.09 * MARK_CHROMA_BOOST, 3);
    expect(red.lightness).toBe(MARK_LEVELS.lightness.dark);
  });

  it("keeps chroma within bounds", () => {
    // Muted art stays a color and vivid art never glares.
    const [muted, vivid] = color([[{ hue: 145, chroma: 0.02 }], [{ hue: 330, chroma: 0.3 }]]);
    expect(muted.chroma).toBe(MARK_MIN_CHROMA);
    expect(vivid.chroma).toBe(MARK_MAX_CHROMA);
  });

  it("uses full color per mode", () => {
    // Yellow has little room in light mode and blue little in dark mode.
    const [yellowDark] = color([[{ hue: 90, chroma: 0.12 }]], [], "dark");
    const [blueLight] = color([[{ hue: 264, chroma: 0.12 }]], [], "light");
    expect(yellowDark.chroma).toBeGreaterThan(maxSrgbChroma(MARK_LEVELS.lightness.light, 90));
    expect(blueLight.chroma).toBeGreaterThan(maxSrgbChroma(MARK_LEVELS.lightness.dark, 264));
  });

  it("blends bars of two-colored art", () => {
    // The bars run from the first color into the second.
    const [mark] = markColors([[{ hue: 80, chroma: 0.09 }, { hue: 225, chroma: 0.08 }]]);
    expect(oklch(mark.color).hue).toBe(80);
    expect(mark.fill).toMatch(/^linear-gradient\(90deg, oklch\([^)]+ 80\), oklch\([^)]+ 225\)\)$/);
  });

  it("fills bars of one-colored art", () => {
    const [mark] = markColors([[{ hue: 80, chroma: 0.09 }]]);
    expect(mark.fill).toBe(mark.color);
  });

  it("falls back to second color", () => {
    // The first color is taken by another game of the week.
    const [orange, logo] = color([[{ hue: 60, chroma: 0.1 }], [{ hue: 70, chroma: 0.1 }, { hue: 225, chroma: 0.1 }]]);
    expect(orange.hue).toBe(60);
    expect(logo.hue).toBe(225);
    const [mark] = markColors([[{ hue: 70, chroma: 0.1 }, { hue: 225, chroma: 0.1 }]], [60]);
    expect(oklch(mark.color).hue).toBe(225);
    // The bars still show the first color, after the one the game is known by this week.
    expect(mark.fill).toMatch(/ 225\), oklch\([^)]+ 70\)\)$/);
  });

  it("nudges only when colors clash", () => {
    // None of the game's colors has room beside the others.
    const [first, second] = color([[{ hue: 27, chroma: 0.12 }], [{ hue: 35, chroma: 0.12 }]]);
    expect(first.hue).toBe(27);
    expect(distance(first.hue, second.hue)).toBeGreaterThanOrEqual(MARK_MIN_HUE_GAP_DEG);
  });

  it("keeps marks inside sRGB", () => {
    const palettes = [[{ hue: 264, chroma: 0.3 }], [{ hue: 100, chroma: 0.3 }], [{ hue: 200, chroma: 0.3 }]];
    for (const mode of ["dark", "light"] as const) {
      for (const mark of color(palettes, [], mode)) {
        expect(mark.lightness).toBe(MARK_LEVELS.lightness[mode]);
        expect(mark.chroma).toBeLessThanOrEqual(maxSrgbChroma(mark.lightness, mark.hue));
      }
    }
  });

  it("greys read in light mode", () => {
    const [[dark], [light]] = [color([[]], [], "dark"), color([[]], [], "light")];
    expect(dark.lightness).toBeGreaterThan(light.lightness);
  });

  it("tints greys past grey steps", () => {
    // The tinted greys stay greyish.
    const marks = color([[], [], [], []]);
    expect(marks.slice(0, 3).every((mark) => mark.chroma === 0)).toBe(true);
    expect(marks[3].chroma).toBeGreaterThan(0);
    expect(marks[3].chroma).toBeLessThanOrEqual(MARK_TINTED_GREY_CHROMA);
  });

  it("leaves distant hues alone", () => {
    const hues = color([[{ hue: 10, chroma: 0.1 }], [{ hue: 120, chroma: 0.1 }], [{ hue: 240, chroma: 0.1 }]]);
    expect(hues.map((mark) => mark.hue)).toEqual([10, 120, 240]);
  });

  it("moves close hue minimally", () => {
    expect(color([[{ hue: 100, chroma: 0.1 }], [{ hue: 110, chroma: 0.1 }]]).map((mark) => mark.hue)).toEqual([100, 130]);
    expect(color([[{ hue: 20, chroma: 0.1 }], [{ hue: 0, chroma: 0.1 }]]).map((mark) => mark.hue)).toEqual([20, 350]);
  });

  it("spreads one color around wheel", () => {
    // Ten games share one color.
    const hues = color(Array.from({ length: 10 }, () => [{ hue: 0, chroma: 0.1 }])).map((mark) => mark.hue);
    for (const [index, hue] of hues.entries()) {
      for (const other of hues.slice(index + 1)) {
        expect(distance(hue, other)).toBeGreaterThanOrEqual(MARK_MIN_HUE_GAP_DEG);
      }
    }
  });

  it("keeps taken hues free", () => {
    const [mark] = color([[{ hue: 290, chroma: 0.12 }]], [293]);
    expect(distance(mark.hue, 293)).toBeGreaterThanOrEqual(MARK_MIN_HUE_GAP_DEG);
  });
});
