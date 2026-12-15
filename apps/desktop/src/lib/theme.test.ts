// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { contrastRatio } from "@/test/contrast";
import { hexToOklch, oklchToHex, type Oklch } from "./color";
import { ACCENT_MIN_CHROMA, GAME_ACCENT, GROUNDS, TINT_LEVELS } from "./constants";
import { markColors } from "./game-tint";
import { app as tauriApp } from "../../src-tauri/tauri.conf.json";
import { app as macApp } from "../../src-tauri/tauri.macos.conf.json";
import {
  ACCENT_SWATCH_IDS,
  DEFAULT_APPEARANCE,
  GROUND_IDS,
  accentColor,
  accentHues,
  accentInUse,
  brandTintHue,
  resolveMode,
  themeTokens,
  windowLook,
  type ThemeMode,
} from "./theme";

const MODES: ThemeMode[] = ["dark", "light"];

/** Every mode, ground and swatch accent. */
const COMBINATIONS = MODES.flatMap((mode) =>
  GROUND_IDS.flatMap((ground) => ACCENT_SWATCH_IDS.map((accent) => ({ mode, ground, accent }))),
);

/** Parses `oklch(l c h)`, with tokens put in. */
function parse(color: string, tokens: Record<string, string> = {}): Oklch {
  const resolved = color.replace(/var\((--[a-z0-9-]+)\)/g, (_, name: string) => tokens[name]);
  const [lightness, chroma, hue] = resolved.slice("oklch(".length, -1).split(" ").map(Number);
  return { lightness, chroma, hue };
}

describe("themeTokens", () => {
  it("keeps graphite default look", () => {
    // The tokens match the look index.css held before.
    const tokens = themeTokens("dark", DEFAULT_APPEARANCE.ground, accentInUse(DEFAULT_APPEARANCE.accent, []));
    const before: Record<string, string> = {
      "--window": "#080809",
      "--ink": "#101112",
      "--surface": "#171819",
      "--raised": "#1d1e20",
      "--hairline": "#2a2b2d",
      "--rule": "#202224",
      "--text": "#f1f2f2",
      "--soft": "#b5b7bb",
      "--faint": "#8a8c90",
      "--accent": "#d1d1d1",
      "--accent-hover": "#e8e8e8",
      "--accent-ink": "#121212",
      "--hairline-strong": "#383a3d",
      "--idle": "#44464b",
      "--amber": "#f0b45b",
      "--sky": "#80b0ff",
      "--destructive": "#ff7a85",
    };
    for (const [token, hex] of Object.entries(before)) {
      const derived = oklchToHex(parse(tokens[token]));
      const channels = (value: string) => [1, 3, 5].map((start) => parseInt(value.slice(start, start + 2), 16));
      const largest = Math.max(...channels(derived).map((channel, index) => Math.abs(channel - channels(hex)[index])));
      expect(largest, `${token} ${derived} vs ${hex}`).toBeLessThanOrEqual(3);
    }
  });

  it.each(COMBINATIONS)("$mode $ground $accent reads well", ({ mode, ground, accent }) => {
    const tokens = themeTokens(mode, ground, accent);
    const color = (token: string) => parse(tokens[token]);
    for (const field of ["--ink", "--surface"]) {
      expect(contrastRatio(color("--text"), color(field))).toBeGreaterThanOrEqual(7);
      expect(contrastRatio(color("--soft"), color(field))).toBeGreaterThanOrEqual(7);
      expect(contrastRatio(color("--faint"), color(field))).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(color("--accent"), color(field))).toBeGreaterThanOrEqual(4.5);
      for (const signal of ["--amber", "--sky", "--destructive"]) {
        expect(contrastRatio(color(signal), color(field)), signal).toBeGreaterThanOrEqual(4.5);
      }
    }
    expect(contrastRatio(color("--faint"), color("--raised"))).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(color("--accent-ink"), color("--accent"))).toBeGreaterThanOrEqual(4.5);
    // Rules and idle time stay visible against the ground.
    expect(contrastRatio(color("--hairline"), color("--ink"))).toBeGreaterThan(1.2);
    expect(contrastRatio(color("--idle"), color("--ink"))).toBeGreaterThanOrEqual(1.5);
    // The panels stand apart from the window around them.
    expect(color("--ink").lightness - color("--window").lightness).toBeGreaterThan(0.025);
    expect(contrastRatio(color("--accent"), color("--idle"))).toBeGreaterThanOrEqual(1.5);
  });

  it.each(MODES)("game tints readable in %s", (mode) => {
    const tokens = themeTokens(mode, "vault", "violet");
    for (let hue = 0; hue < 360; hue += 30) {
      const tint = (role: keyof typeof TINT_LEVELS) =>
        parse(`oklch(var(--tint-${role}) ${TINT_LEVELS[role].chroma} ${hue})`, tokens);
      for (const field of [tint("fill"), tint("wash")]) {
        expect(contrastRatio(tint("ink"), field)).toBeGreaterThanOrEqual(4.5);
        expect(contrastRatio(tint("soft"), field)).toBeGreaterThanOrEqual(4.5);
      }
      expect(contrastRatio(tint("muted"), tint("wash"))).toBeGreaterThanOrEqual(4.5);
    }
  });

  it.each(MODES)("journal marks contrast in %s", (mode) => {
    // Each mark stands apart from the ground.
    const tokens = themeTokens(mode, "vault", "violet");
    const colors = Array.from({ length: 12 }, (_, index) => ({ hue: index * 30, chroma: 0.15 }));
    const marks = [...markColors(colors.map((color) => [color]), [], mode), ...markColors([[], [], []], [], mode)];
    for (const { color } of marks) {
      expect(contrastRatio(parse(color), parse(tokens["--ink"]))).toBeGreaterThanOrEqual(3);
    }
  });

  it.each(COMBINATIONS)("$mode $ground $accent gains contrast", ({ mode, ground, accent }) => {
    // The system asks for more contrast.
    const usual = themeTokens(mode, ground, accent);
    const most = themeTokens(mode, ground, accent, 1);
    const color = (tokens: Record<string, string>, token: string) => parse(tokens[token]);
    for (const field of ["--ink", "--surface"]) {
      expect(contrastRatio(color(most, "--faint"), color(most, field))).toBeGreaterThanOrEqual(7);
    }
    for (const line of ["--rule", "--hairline", "--hairline-strong", "--faint", "--soft"]) {
      expect(contrastRatio(color(most, line), color(most, "--ink")), line).toBeGreaterThan(
        contrastRatio(color(usual, line), color(usual, "--ink")),
      );
    }
    // Only text and lines change, and a level past the ends counts as the end.
    for (const token of ["--ink", "--text", "--accent", "--window"]) expect(most[token]).toBe(usual[token]);
    expect(themeTokens(mode, ground, accent, 0)).toEqual(usual);
    expect(themeTokens(mode, ground, accent, 3)).toEqual(most);
  });

  it("sets tokens for both modes", () => {
    const dark = themeTokens("dark", "graphite", "teal");
    const light = themeTokens("light", "graphite", "teal");
    expect(Object.keys(dark).sort()).toEqual(Object.keys(light).sort());
    expect(parse(light["--ink"]).lightness).toBeGreaterThan(parse(dark["--ink"]).lightness);
    expect(parse(light["--text"]).lightness).toBeLessThan(parse(dark["--text"]).lightness);
  });
});

describe("accentInUse", () => {
  it("game accent takes strongest color", () => {
    // The color comes from the game in front.
    const accent = accentInUse(GAME_ACCENT, [
      { hue: 200, chroma: 0.12 },
      { hue: 20, chroma: 0.15 },
    ]);
    expect(Math.abs(accentColor(accent, "dark").hue - 200)).toBeLessThan(2);
    expect(accentColor(accent, "dark").grey).toBe(false);
  });

  it("is neutral without strong color", () => {
    // A picked accent stays as it is.
    expect(accentColor(accentInUse(GAME_ACCENT, []), "dark").grey).toBe(true);
    expect(accentInUse("teal", [{ hue: 200, chroma: 0.12 }])).toBe("teal");
    expect(accentInUse("#aa3355", [])).toBe("#aa3355");
  });

  it("keeps no journal hue free", () => {
    // The game accent is a game's own color.
    expect(accentHues(GAME_ACCENT)).toEqual([]);
    expect(DEFAULT_APPEARANCE.accent).toBe(GAME_ACCENT);
  });
});

describe("accentColor", () => {
  it("brings colors to mode lightness", () => {
    for (const hex of ["#ff0000", "#204060", "#ffee88", "#00ff88"]) {
      for (const mode of MODES) {
        const picked = accentColor(hex, mode);
        const swatch = accentColor("violet", mode);
        expect(picked.lightness).toBe(swatch.lightness);
        expect(Math.abs(picked.hue - hexToOklch(hex)!.hue)).toBeLessThan(1);
      }
    }
  });

  it("keeps a picked grey grey", () => {
    for (const hex of ["#000000", "#ffffff", "#808080"]) {
      const color = accentColor(hex, "dark");
      expect(color.grey).toBe(true);
      expect(color.chroma).toBe(0);
    }
    expect(accentHues("#808080")).toEqual([]);
  });

  it("gives muted color enough chroma", () => {
    expect(accentColor("#6b5f73", "dark").chroma).toBeGreaterThanOrEqual(ACCENT_MIN_CHROMA);
  });

  it("neutral accent for unknown value", () => {
    expect(accentColor("nonsense", "dark").grey).toBe(true);
  });
});

describe("brandTintHue", () => {
  it("takes accent or ground hue", () => {
    // A grey accent takes the ground's hue.
    for (const mode of MODES) {
      expect(brandTintHue(mode, "midnight", "#808080")).toBe(Math.round(GROUNDS.midnight.hue));
      expect(Math.abs(brandTintHue(mode, "midnight", "#ff0000") - hexToOklch("#ff0000")!.hue)).toBeLessThan(1);
    }
  });
});

describe("resolveMode", () => {
  it("follows system only when asked", () => {
    expect(resolveMode("system", true)).toBe("dark");
    expect(resolveMode("system", false)).toBe("light");
    expect(resolveMode("light", true)).toBe("light");
    expect(resolveMode("dark", false)).toBe("dark");
  });
});

describe("windowLook", () => {
  it("gives plain colors for every combination", () => {
    for (const { mode, ground, accent } of COMBINATIONS) {
      const { theme, ...colors } = windowLook(mode, ground, accent, mode);
      expect(theme).toBe(mode);
      for (const color of Object.values(colors)) expect(color).toMatch(/^#[0-9a-f]{6}$/);
    }
  });

  it("draws logo in dark accent", () => {
    // It does so in light mode too.
    expect(windowLook("light", "umber", "orange", "light").iconAccent).toBe(windowLook("dark", "umber", "orange", "dark").iconAccent);
    expect(windowLook("dark", "vault", "violet", "dark").iconAccent).not.toBe(windowLook("dark", "vault", "orange", "dark").iconAccent);
  });

  it("title bar matches window", () => {
    // The window is the tone around the panels.
    const dark = windowLook("dark", "umber", "orange", "dark");
    const light = windowLook("light", "umber", "orange", "light");
    expect(dark.titleBar).toBe(oklchToHex(parse(themeTokens("dark", "umber", "orange")["--window"])));
    expect(contrastRatio(hexToOklch(dark.titleText)!, hexToOklch(dark.titleBar)!)).toBeGreaterThan(7);
    expect(contrastRatio(hexToOklch(light.titleText)!, hexToOklch(light.titleBar)!)).toBeGreaterThan(7);
    expect(light.border).toBe(oklchToHex(accentColor("orange", "light")));
  });

  it("window opens in default ground", () => {
    // The window and its webview show it until the core knows the page's look.
    const look = windowLook("dark", DEFAULT_APPEARANCE.ground, accentInUse(DEFAULT_APPEARANCE.accent, []), DEFAULT_APPEARANCE.mode);
    expect(DEFAULT_APPEARANCE.mode).toBe("dark");
    expect(tauriApp.windows[0].backgroundColor).toBe(look.titleBar);
    // A Mac builds its window from a config of its own.
    expect(macApp.windows[0].backgroundColor).toBe(look.titleBar);
  });

  it("title bar gets chosen mode", () => {
    expect(windowLook("dark", "vault", "violet", "system").theme).toBe("system");
  });

  it("keeps violet swatch as before", () => {
    // The swatch stays at the logo's earlier violet.
    const channels = (hex: string) => [1, 3, 5].map((start) => parseInt(hex.slice(start, start + 2), 16));
    const drawn = channels(windowLook("dark", "vault", "violet", "dark").iconAccent);
    for (const [index, channel] of channels("#9d7cff").entries()) expect(Math.abs(drawn[index] - channel)).toBeLessThanOrEqual(2);
  });
});
