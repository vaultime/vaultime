// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { markAfter, marksBetween, markWords, nextProgress } from "./milestones";

describe("hour marks", () => {
  it("go by list, then thousands", () => {
    // Past the listed marks comes one every thousand hours.
    expect(markAfter(0)).toBe(10);
    expect(markAfter(10)).toBe(25);
    expect(markAfter(999)).toBe(1000);
    expect(markAfter(1000)).toBe(2000);
    expect(markAfter(2500)).toBe(3000);
  });

  it("finds marks a stretch passed", () => {
    expect(marksBetween(9 * HOUR_MS, 26 * HOUR_MS)).toEqual([10, 25]);
    expect(marksBetween(10 * HOUR_MS, 11 * HOUR_MS)).toEqual([]);
    expect(marksBetween(0, 10 * HOUR_MS)).toEqual([10]);
  });

  it("measures the way to the next", () => {
    expect(nextProgress({ hours: 100, from_hours: 50, left_ms: 25 * HOUR_MS })).toBe(0.5);
    expect(nextProgress({ hours: 10, from_hours: 0, left_ms: 10 * HOUR_MS })).toBe(0);
    expect(nextProgress({ hours: 2000, from_hours: 1000, left_ms: 100 * HOUR_MS })).toBe(0.9);
  });

  it("names marks in words", () => {
    expect(markWords(10)).toBe("ten hours");
    expect(markWords(100)).toBe("a hundred hours");
    expect(markWords(250)).toBe("two hundred fifty hours");
    expect(markWords(1000)).toBe("a thousand hours");
    expect(markWords(3000)).toBe("three thousand hours");
  });
});
