// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { percentOf, rankedPart, tookPercent } from "./shares";

describe("shares", () => {
  it("reads 100 % only for all", () => {
    expect(percentOf(996, 1000)).toBe(99);
    expect(percentOf(1000, 1000)).toBe(100);
    expect(tookPercent(1996, 2000)).toBe(99);
    expect(percentOf(425, 1000)).toBe(43);
    expect(percentOf(5, 0)).toBe(0);
  });

  it("ranks by active time first", () => {
    const top = { activeMs: 10, runtimeMs: 100 };
    expect(rankedPart(top, { activeMs: 40, playedMs: 130 })).toEqual({ partMs: 10, wholeMs: 40, active: true });
    expect(rankedPart({ activeMs: 0, runtimeMs: 100 }, { activeMs: 0, playedMs: 130 })).toEqual({
      partMs: 100,
      wholeMs: 130,
      active: false,
    });
  });
});
