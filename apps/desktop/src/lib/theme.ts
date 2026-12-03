// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The look the player picks: dark or light, a ground tone, an accent color
// and a background picture. The color tokens of index.css are derived from
// the first three, so every combination stays readable.

import {
  ACCENT_GREY_MAX_CHROMA,
  ACCENT_HOVER_CHROMA_SCALE,
  ACCENT_LEVELS,
  ACCENT_MIN_CHROMA,
  ACCENT_SWATCHES,
  BACKGROUND_BLUR_PX,
  BACKGROUND_DIM_PERCENT,
  BACKGROUND_SOURCES,
  CONTRAST_LINE_SHARE,
  CONTRAST_TEXT_SHARE,
  DEFAULT_LOOK,
  DEFAULT_TEXT_SIZE_PERCENT,
  GAME_ACCENT,
  GLINT_LIGHTNESS,
  GROUND_LEVELS,
  GROUNDS,
  NO_GAME_ACCENT,
  SCRIM_LIGHTNESS,
  SIGNAL_LEVELS,
  TEXT_SIZE_CHOICES_PERCENT,
  TINT_LEVELS,
} from "@/lib/constants";
import { formatOklch, hexToOklch, maxSrgbChroma, oklchToHex, type Oklch } from "@/lib/color";
import type { ArtColor } from "@/lib/game-tint";
import type { WindowLook } from "@/lib/types";

export type ThemeMode = "dark" | "light";
export type ModeChoice = ThemeMode | "system";
export type GroundId = keyof typeof GROUNDS;
export type AccentSwatch = keyof typeof ACCENT_SWATCHES;

export const MODE_CHOICES: ModeChoice[] = ["dark", "light", "system"];
export const GROUND_IDS = Object.keys(GROUNDS) as GroundId[];
export const ACCENT_SWATCH_IDS = Object.keys(ACCENT_SWATCHES) as AccentSwatch[];

export type BackgroundSource = (typeof BACKGROUND_SOURCES)[number];
export type TextSize = (typeof TEXT_SIZE_CHOICES_PERCENT)[number];

export interface Appearance {
  mode: ModeChoice;
  ground: GroundId;
  /** The color of the game in front, a swatch name or a `#rrggbb` color the player picked. */
  accent: string;
  /** The art of the game in front, the picture the player chose or none. */
  source: BackgroundSource;
  /** Share of the ground over the background picture, in percent. */
  dim: number;
  /** Blur of the background picture, in pixels. */
  blur: number;
  /** The game that lights the pages not about one, null for the one playing or played last. */
  game: string | null;
  /** The text size on a desktop, in percent. */
  textSize: TextSize;
}

export const DEFAULT_APPEARANCE: Appearance = {
  mode: DEFAULT_LOOK.mode,
  ground: DEFAULT_LOOK.ground,
  accent: DEFAULT_LOOK.accent,
  source: "game",
  dim: BACKGROUND_DIM_PERCENT.default,
  blur: BACKGROUND_BLUR_PX.default,
  game: null,
  textSize: DEFAULT_TEXT_SIZE_PERCENT,
};

const HEX_COLOR = /^#[0-9a-f]{6}$/i;

function isSwatch(value: string): value is AccentSwatch {
  return Object.hasOwn(ACCENT_SWATCHES, value);
}

/** A game accent, a swatch name or a `#rrggbb` color. */
export function isAccent(value: string | undefined): value is string {
  return value !== undefined && (value === GAME_ACCENT || isSwatch(value) || HEX_COLOR.test(value));
}

interface AccentColor extends Oklch {
  /** A grey accent has no hue to keep free. */
  grey: boolean;
}

/**
 * The accent at the lightness of the mode. The hue stays, chroma is cut to
 * what fits sRGB, and a picked grey stays grey.
 */
export function accentColor(accent: string, mode: ThemeMode): AccentColor {
  const levels = ACCENT_LEVELS[mode];
  const picked = isSwatch(accent)
    ? ACCENT_SWATCHES[accent]
    : (hexToOklch(accent) ?? hexToOklch(NO_GAME_ACCENT)!);
  if (picked.chroma < ACCENT_GREY_MAX_CHROMA) {
    return { lightness: levels.grey, chroma: 0, hue: 0, grey: true };
  }
  const chroma = Math.min(
    Math.max(picked.chroma, ACCENT_MIN_CHROMA),
    maxSrgbChroma(levels.lightness, picked.hue),
  );
  return { lightness: levels.lightness, chroma, hue: picked.hue, grey: false };
}

/**
 * The accent to color the app with: the strongest color of the art of the
 * game in front for the game accent, a grey where it has none.
 */
export function accentInUse(accent: string, colors: ArtColor[]): string {
  if (accent !== GAME_ACCENT) return accent;
  const strongest = colors[0];
  return strongest
    ? oklchToHex({ lightness: ACCENT_LEVELS.dark.lightness, chroma: strongest.chroma, hue: strongest.hue })
    : NO_GAME_ACCENT;
}

/**
 * The hue journal marks keep free, none for a grey accent or the game
 * accent, which is the color of a game itself.
 */
export function accentHues(accent: string): number[] {
  if (accent === GAME_ACCENT) return [];
  const color = accentColor(accent, "dark");
  return color.grey ? [] : [color.hue];
}

/** The hue of the tint of pages that are not about one game: the accent's, a grey accent the ground's. */
export function brandTintHue(mode: ThemeMode, groundId: GroundId, accent: string): number {
  const color = accentColor(accent, mode);
  return Math.round(color.grey ? GROUNDS[groundId].hue : color.hue);
}

/** The mode a choice stands for, given whether the system is dark. */
export function resolveMode(choice: ModeChoice, systemDark: boolean): ThemeMode {
  if (choice === "system") return systemDark ? "dark" : "light";
  return choice;
}

/** Roles of the ground that more contrast brings nearer another, with the share of the way. */
const CONTRAST_STEPS: [keyof typeof GROUND_LEVELS, keyof typeof GROUND_LEVELS, number][] = [
  ["faint", "text", CONTRAST_TEXT_SHARE],
  ["soft", "text", CONTRAST_TEXT_SHARE],
  ["rule", "faint", CONTRAST_LINE_SHARE],
  ["hairline", "faint", CONTRAST_LINE_SHARE],
  ["hairline-strong", "faint", CONTRAST_LINE_SHARE],
];

/**
 * Every color token of index.css, plus the levels game tints and marks read.
 * More contrast, from 0 to 1 as the system asks for it, brings faint text
 * and lines nearer the text.
 */
export function themeTokens(mode: ThemeMode, groundId: GroundId, accent: string, contrast = 0): Record<string, string> {
  const ground = GROUNDS[groundId];
  const tokens: Record<string, string> = {};

  const lightnesses = Object.fromEntries(
    Object.entries(GROUND_LEVELS).map(([role, levels]) => [role, levels[mode].lightness]),
  ) as Record<keyof typeof GROUND_LEVELS, number>;
  const more = Math.min(1, Math.max(0, contrast));
  for (const [role, toward, share] of CONTRAST_STEPS) {
    lightnesses[role] += (GROUND_LEVELS[toward][mode].lightness - lightnesses[role]) * share * more;
  }
  for (const [role, levels] of Object.entries(GROUND_LEVELS)) {
    const lightness = lightnesses[role as keyof typeof GROUND_LEVELS];
    tokens[`--${role}`] = formatOklch({ lightness, chroma: levels[mode].chroma * ground.chroma, hue: ground.hue });
  }

  const levels = ACCENT_LEVELS[mode];
  const color = accentColor(accent, mode);
  tokens["--accent"] = formatOklch(color);
  tokens["--accent-hover"] = formatOklch({
    lightness: color.grey ? levels.greyHover : levels.hover,
    chroma: Math.min(color.chroma * ACCENT_HOVER_CHROMA_SCALE, maxSrgbChroma(levels.hover, color.hue)),
    hue: color.hue,
  });
  tokens["--accent-ink"] = formatOklch({
    lightness: levels.ink,
    chroma: color.grey ? 0 : levels.inkChroma,
    hue: color.hue,
  });
  tokens["--accent-hue"] = String(brandTintHue(mode, groundId, accent));

  for (const [name, signal] of Object.entries(SIGNAL_LEVELS)) {
    tokens[`--${name}`] = formatOklch(signal[mode]);
  }
  tokens["--scrim"] = formatOklch({ lightness: SCRIM_LIGHTNESS[mode], chroma: 0, hue: 0 });
  tokens["--glint"] = formatOklch({ lightness: GLINT_LIGHTNESS[mode], chroma: 0, hue: 0 });

  for (const [role, level] of Object.entries(TINT_LEVELS)) {
    tokens[`--tint-${role}`] = String(level[mode]);
  }
  return tokens;
}

/**
 * Colors for the window around the panels and the mode the player chose, for
 * the title bar. The logo keeps its own dark tile, so it takes the accent of
 * dark mode in either mode.
 */
export function windowLook(mode: ThemeMode, groundId: GroundId, accent: string, choice: ModeChoice): WindowLook {
  return {
    theme: choice,
    iconAccent: oklchToHex(accentColor(accent, "dark")),
    titleBar: oklchToHex(groundColor(mode, groundId, "window")),
    titleText: oklchToHex(groundColor(mode, groundId, "text")),
    border: oklchToHex(accentColor(accent, mode)),
  };
}

/** The ground and text colors of a combination, for previews and tests. */
export function groundColor(mode: ThemeMode, groundId: GroundId, role: keyof typeof GROUND_LEVELS): Oklch {
  const ground = GROUNDS[groundId];
  const { lightness, chroma } = GROUND_LEVELS[role][mode];
  return { lightness, chroma: chroma * ground.chroma, hue: ground.hue };
}
