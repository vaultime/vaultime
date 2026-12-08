// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { screen, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";
import { rowsThatFit } from "./rail-fit";

beforeAll(() => loadSampleData());

/** The library's rows, the rule and label of the games played last, and each of them, in pixels. */
const LIBRARY_PX = 200;
const HEADER_PX = 47;
const GAME_PX = 44;

const kept = Element.prototype.getBoundingClientRect;

/** Lays the rail out as a browser would, its middle `area` pixels high and each game `game` pixels. */
function layOut(area: number, game = GAME_PX) {
  const games = (element: Element) => element.querySelectorAll("[data-rail-recent] li").length;
  const heightOf = (element: Element) => {
    if (element.hasAttribute("data-rail-area")) return area;
    if (element.hasAttribute("data-rail-content")) {
      const shown = games(element);
      return LIBRARY_PX + (shown > 0 ? HEADER_PX + shown * game : 0);
    }
    if (element.hasAttribute("data-rail-recent")) return HEADER_PX + games(element) * game;
    if (element.closest("[data-rail-recent]")) {
      return element.tagName === "UL" ? element.children.length * game : element.tagName === "LI" ? game : 0;
    }
    return 0;
  };
  Element.prototype.getBoundingClientRect = function (this: Element) {
    return DOMRect.fromRect({ width: 0, height: heightOf(this) });
  };
}

afterEach(() => {
  Element.prototype.getBoundingClientRect = kept;
});

/** The rail of the app opened with its middle `area` pixels high, once the library has loaded. */
async function railAt(area: number, game = GAME_PX) {
  layOut(area, game);
  openApp("/settings");
  const rail = await screen.findByRole("navigation", { name: "Main" }, { timeout: 8000 });
  // The link shows before the library loads, its count only after.
  await within(rail).findByRole("link", { name: /^All games\s*[1-9]/ }, { timeout: 8000 });
  return rail;
}

describe("the rail", () => {
  it("counts the rows that fit whole", () => {
    expect(rowsThatFit(100, 47, 44, 0, 5)).toBe(1);
    expect(rowsThatFit(46, 47, 44, 0, 5)).toBe(0);
    expect(rowsThatFit(1000, 47, 44, 1, 5)).toBe(5);
    // Before a row was measured.
    expect(rowsThatFit(0, 0, 0, 0, 3)).toBe(3);
  });

  it("shows only games that fit whole", { timeout: 20_000 }, async () => {
    const rail = await railAt(LIBRARY_PX + HEADER_PX + GAME_PX + 20);
    expect(within(rail).getByText("Recently played")).toBeTruthy();
    expect(rail.querySelectorAll("[data-rail-recent] li")).toHaveLength(1);
    expect(rail.querySelector("[data-rail-area]")?.className).not.toContain("mask-image");
  });

  it("counts rows a fraction of a pixel high", { timeout: 20_000 }, async () => {
    // Whole pixels would count two games of 44 where only one of 44.4 fits whole.
    const rail = await railAt(LIBRARY_PX + HEADER_PX + 2 * 44.4 - 0.5, 44.4);
    expect(rail.querySelectorAll("[data-rail-recent] li")).toHaveLength(1);
  });

  it("drops the label without a row", { timeout: 20_000 }, async () => {
    const rail = await railAt(LIBRARY_PX + HEADER_PX + GAME_PX - 1);
    expect(within(rail).queryByText("Recently played")).toBeNull();
  });

  it("fades a library taller than the window", { timeout: 20_000 }, async () => {
    const rail = await railAt(LIBRARY_PX - 50);
    expect(within(rail).queryByText("Recently played")).toBeNull();
    expect(rail.querySelector("[data-rail-area]")?.className).toContain("mask-image");
  });
});
