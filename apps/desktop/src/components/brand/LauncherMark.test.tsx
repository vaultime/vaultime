// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ANDROID_LAUNCHER } from "@/lib/constants";
import { launcherName } from "@/lib/links";
import { LauncherMark } from "./LauncherMark";
import LAUNCHER_SYMBOLS from "./launcher-symbols.json";

const BRAND_MARKS = ["steam", "epic", "gog", "battlenet", "ea", "ubisoft", "riot", "rockstar", "itch", "legacy", "heroic", "lutris"];

// Simple Icons dropped Xbox and Amazon at their owners' request, and
// HoYoverse's terms forbid using its logos, so they get plain symbols.
const SYMBOLS: Record<string, string[]> = LAUNCHER_SYMBOLS;

// Wargaming and Big Fish were never in Simple Icons.
const WITHOUT_A_MARK = ["wargaming", "bigfish"];

// The Lucide icons the symbols are drawn from, which no other part of the
// pages draws, so a symbol only ever means its launcher.
const SYMBOL_ICONS = ["Gamepad2", "Sparkles", "Package"];

/** Whether the launcher drew its filled brand mark rather than a line icon. */
function drawsBrandMark(launcher: string) {
  const { container, unmount } = render(<LauncherMark launcher={launcher} />);
  const filled = container.querySelector('svg[fill="currentColor"]') !== null;
  unmount();
  return filled;
}

describe("LauncherMark", () => {
  it("draws every free brand mark", () => {
    for (const launcher of BRAND_MARKS) {
      expect(launcherName(launcher), launcher).not.toBeNull();
      expect(drawsBrandMark(launcher), launcher).toBe(true);
    }
  });

  it("draws Android robot for phones", () => {
    expect(drawsBrandMark(ANDROID_LAUNCHER)).toBe(true);
  });

  it("keeps symbols for launchers alone", () => {
    const sources = import.meta.glob<string>(["../../**/*.{ts,tsx}", "!../../**/*.test.*"], {
      query: "?raw",
      import: "default",
      eager: true,
    });
    const drawn = Object.entries(sources).flatMap(([file, text]) =>
      [...text.matchAll(/import\s*{([^}]*)}\s*from\s*"lucide-react"/g)].flatMap(([, names]) =>
        names
          .split(",")
          .map((name) => name.trim())
          .filter((name) => SYMBOL_ICONS.includes(name))
          .map((name) => `${file}: ${name}`),
      ),
    );
    expect(drawn).toEqual([]);
  });

  it("draws symbols for unmarked launchers", () => {
    expect(Object.keys(SYMBOLS).sort()).toEqual(["amazon", "hoyoplay", "xbox"]);
    for (const [launcher, paths] of Object.entries(SYMBOLS)) {
      expect(launcherName(launcher), launcher).not.toBeNull();
      expect(BRAND_MARKS, launcher).not.toContain(launcher);
      const { container, unmount } = render(<LauncherMark launcher={launcher} />);
      const drawn = [...container.querySelectorAll("svg path")].map((path) => path.getAttribute("d"));
      unmount();
      expect(drawn, launcher).toEqual(paths);
    }
  });

  it("shows shop for the rest", () => {
    for (const launcher of WITHOUT_A_MARK) {
      expect(launcherName(launcher), launcher).not.toBeNull();
      expect(drawsBrandMark(launcher), launcher).toBe(false);
    }
  });
});
