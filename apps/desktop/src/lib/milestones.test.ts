// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { markWords, nextProgress } from "./milestones";

describe("hour marks", () => {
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
