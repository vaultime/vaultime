// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { nextRadio, radioTabIndex } from "./radio-group";

describe("nextRadio", () => {
  it("arrow keys move and wrap", () => {
    expect(nextRadio("ArrowRight", 0, 3)).toBe(1);
    expect(nextRadio("ArrowDown", 2, 3)).toBe(0);
    expect(nextRadio("ArrowLeft", 0, 3)).toBe(2);
    expect(nextRadio("ArrowUp", 1, 3)).toBe(0);
  });

  it("jumps to either end", () => {
    // Home goes to the first radio and End to the last.
    expect(nextRadio("Home", 2, 3)).toBe(0);
    expect(nextRadio("End", 0, 3)).toBe(2);
  });

  it("leaves other keys alone", () => {
    expect(nextRadio("Enter", 0, 3)).toBeNull();
    expect(nextRadio("ArrowRight", 0, 0)).toBeNull();
  });
});

describe("radioTabIndex", () => {
  it("checked radio is tab stop", () => {
    expect([false, true, false].map((checked, index) => radioTabIndex(checked, index, true))).toEqual([-1, 0, -1]);
  });

  it("first radio is fallback stop", () => {
    // No radio is checked.
    expect([false, false].map((checked, index) => radioTabIndex(checked, index, false))).toEqual([0, -1]);
  });
});
