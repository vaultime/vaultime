// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { at, session } from "@/test/sessions";
import { estimatePlayBefore } from "@/test/play-estimates";
import { markAfter, markBefore, marksBetween, markWords, nextMark, reachedMarks } from "./milestones";

describe("hour marks", () => {
  it("go by list, then thousands", () => {
    // Past the listed marks comes one every thousand hours.
    expect(markAfter(0)).toBe(10);
    expect(markAfter(10)).toBe(25);
    expect(markAfter(999)).toBe(1000);
    expect(markAfter(1000)).toBe(2000);
    expect(markAfter(2500)).toBe(3000);
    expect(markBefore(10)).toBe(0);
    expect(markBefore(100)).toBe(50);
    expect(markBefore(2000)).toBe(1000);
    expect(markBefore(3000)).toBe(2000);
  });

  it("finds marks a stretch passed", () => {
    expect(marksBetween(9 * HOUR_MS, 26 * HOUR_MS)).toEqual([10, 25]);
    expect(marksBetween(10 * HOUR_MS, 11 * HOUR_MS)).toEqual([]);
    expect(marksBetween(0, 10 * HOUR_MS)).toEqual([10]);
  });

  it("tells distance to next mark", () => {
    expect(nextMark(75 * HOUR_MS)).toEqual({ mark: 100, progress: 0.5, leftMs: 25 * HOUR_MS });
    expect(nextMark(0)).toEqual({ mark: 10, progress: 0, leftMs: 10 * HOUR_MS });
  });

  it("names marks in words", () => {
    expect(markWords(10)).toBe("ten hours");
    expect(markWords(100)).toBe("a hundred hours");
    expect(markWords(250)).toBe("two hundred fifty hours");
    expect(markWords(1000)).toBe("a thousand hours");
    expect(markWords(3000)).toBe("three thousand hours");
  });
});

describe("reachedMarks", () => {
  it("gives marks their passing session", () => {
    // A mark that play before Vaultime passed has no session.
    const first = session(at(2026, 3, 1, 20, 0), 5 * 60, { id: "first" });
    const second = session(at(2026, 3, 2, 20, 0), 20 * 60, { id: "second" });
    const before = estimatePlayBefore([second, first], [second, first], { [first.game_id]: 12 * HOUR_MS });
    const reached = reachedMarks([second, first], before, 12 * HOUR_MS);
    expect(reached.map(({ mark, session }) => [mark, session?.id ?? null])).toEqual([
      [10, null],
      [25, "second"],
    ]);
  });
});
