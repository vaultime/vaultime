// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { JOURNAL_MIN_SPAN_PERCENT } from "@/lib/constants";
import { placeOnDay } from "./strip";

const percentOf = (hours: number) => (hours / 24) * 100;

describe("placeOnDay", () => {
  const day = new Date(2026, 8, 29);

  it("places play by clock", () => {
    const place = placeOnDay(new Date(2026, 8, 29, 20), new Date(2026, 8, 29, 22, 30), day);
    expect(place.left).toBeCloseTo(percentOf(20));
    expect(place.width).toBeCloseTo(percentOf(2.5));
  });

  it("runs late play to end", () => {
    // Play that ends at the next midnight, or later, runs to the end of the strip.
    expect(placeOnDay(new Date(2026, 8, 29, 23), new Date(2026, 8, 30), day).width).toBeCloseTo(percentOf(1));
    const pastMidnight = placeOnDay(new Date(2026, 8, 29, 23), new Date(2026, 8, 30, 2), day);
    expect(pastMidnight.left + pastMidnight.width).toBeCloseTo(100);
  });

  it("keeps short late part whole", () => {
    // The short part sits at the end of the day.
    const place = placeOnDay(new Date(2026, 8, 29, 23, 59), new Date(2026, 8, 29, 23, 59, 30), day);
    expect(place.width).toBe(JOURNAL_MIN_SPAN_PERCENT);
    expect(place.left + place.width).toBeCloseTo(100);
  });

  it("places long days by clock", () => {
    // The day has 25 hours where the clocks go back.
    const longDay = new Date(2026, 9, 25);
    const place = placeOnDay(new Date(2026, 9, 25, 23), new Date(2026, 9, 26), longDay);
    expect(place.left).toBeCloseTo(percentOf(23));
    expect(place.width).toBeCloseTo(percentOf(1));
  });
});
