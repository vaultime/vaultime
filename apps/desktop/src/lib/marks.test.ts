// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { Milestone } from "@/lib/types";
import { lineKey, lineMarkPhrase, lineMarks, marksBySession, type LineMark } from "./marks";

/** An hour mark the core found, passed by `sessionId` on `day`. */
const hours = (sessionId: string, day: string, count: number): Milestone => ({
  game_id: "game",
  session_id: sessionId,
  day,
  what: { kind: "hours", hours: count },
});

/** What each line shows, by its key, a mark as its hours or its kind. */
const shown = (found: Map<string, LineMark[]>) =>
  Object.fromEntries([...found].map(([key, marks]) => [key, marks.map((mark) => (mark.kind === "hours" ? mark.hours : mark.kind))]));

describe("the marks of a line", () => {
  it("keeps the highest per line", () => {
    // A long first session passes ten and twenty-five hours.
    const found = lineMarks([hours("a", "2026-10-05", 10), hours("a", "2026-10-05", 25)], [
      { dayKey: "2026-10-05", sessionIds: ["a"] },
    ]);
    expect(shown(found)).toEqual({ [lineKey("a", "2026-10-05")]: [25] });
  });

  it("hangs under the next day's line", () => {
    // Passed after midnight, under the line that continues the session there.
    const found = lineMarks([hours("a", "2026-10-06", 100)], [
      { dayKey: "2026-10-06", sessionIds: ["a"] },
      { dayKey: "2026-10-05", sessionIds: ["a"] },
    ]);
    expect(shown(found)).toEqual({ [lineKey("a", "2026-10-06")]: [100] });
  });

  it("hangs the week's longest", () => {
    const found = lineMarks([hours("a", "2026-10-05", 10)], [{ dayKey: "2026-10-05", sessionIds: ["a", "b"] }], {
      weekLongest: "a",
      startDay: () => "2026-10-05",
    });
    expect(shown(found)).toEqual({ [lineKey("a", "2026-10-05")]: [10, "longest_week"] });
  });

  it("caps marks per day", () => {
    // Four lines with a mark each, the last one gives way.
    const ids = ["a", "b", "c", "d"];
    const found = lineMarks(
      ids.map((id) => hours(id, "2026-10-05", 10)),
      [{ dayKey: "2026-10-05", sessionIds: ids }],
    );
    expect(Object.keys(shown(found))).toEqual(["a", "b", "c"].map((id) => lineKey(id, "2026-10-05")));
  });

  it("caps marks per line", () => {
    // Two marks and the week's longest, room for two, the longest gives way.
    const found = lineMarks(
      [hours("a", "2026-10-05", 10), hours("a", "2026-10-05", 25)],
      [{ dayKey: "2026-10-05", sessionIds: ["a"] }],
      { weekLongest: "a", startDay: () => "2026-10-05" },
    );
    expect(shown(found)).toEqual({ [lineKey("a", "2026-10-05")]: [25, "longest_week"] });
  });

  it("moves a copy's mark to its line", () => {
    const found = lineMarks([hours("copy", "2026-10-05", 50)], [{ dayKey: "2026-10-05", sessionIds: ["line"] }], {
      lineOf: (id) => (id === "copy" ? "line" : id),
    });
    expect(shown(found)).toEqual({ [lineKey("line", "2026-10-05")]: [50] });
  });

  it("skips marks before Vaultime", () => {
    const before: Milestone = { game_id: "game", session_id: null, day: null, what: { kind: "hours", hours: 10 } };
    expect(lineMarks([before], [{ dayKey: "2026-10-05", sessionIds: ["a"] }]).size).toBe(0);
  });
});

describe("the records of a line", () => {
  const record = (kind: "longest_game" | "longest_year", sessionId = "a"): Milestone => ({
    game_id: "game",
    session_id: sessionId,
    day: "2026-10-05",
    what: kind === "longest_game" ? { kind, runtime_ms: 0, beaten_ms: 0 } : { kind, runtime_ms: 0, year: 2026 },
  });
  const day = [{ dayKey: "2026-10-05", sessionIds: ["a"] }];
  const key = lineKey("a", "2026-10-05");

  it("prefers the year's record", () => {
    const found = lineMarks([hours("a", "2026-10-05", 10), record("longest_game"), record("longest_year")], day, {
      weekLongest: "a",
      startDay: () => "2026-10-05",
    });
    expect(shown(found)).toEqual({ [key]: [10, "longest_year"] });
    const [, both] = found.get(key)!;
    expect(lineMarkPhrase(both, "Kessler Line")).toEqual({
      before: "Your longest session yet, of the year and of ",
      em: "Kessler Line",
      after: ".",
    });
  });

  it("puts the game's before the week's", () => {
    const found = lineMarks([record("longest_game")], day, { weekLongest: "a", startDay: () => "2026-10-05" });
    expect(shown(found)).toEqual({ [key]: ["longest_game"] });
    expect(lineMarkPhrase(found.get(key)![0], "Kessler Line")).toEqual({
      before: "Your longest session yet in ",
      em: "Kessler Line",
      after: ".",
    });
  });

  it("words the year's alone", () => {
    const [mark] = lineMarks([record("longest_year")], day).get(key)!;
    expect(lineMarkPhrase(mark, "Kessler Line")).toEqual({ before: "Your longest session of the year yet." });
  });
});

describe("the marks of a game's lines", () => {
  it("groups them by session", () => {
    const found = marksBySession({
      reached: [hours("a", "2026-10-05", 10), hours("a", "2026-10-06", 25), hours("b", "2026-10-09", 50)],
      next: { hours: 100, from_hours: 50, left_ms: 0 },
    });
    expect(shown(found)).toEqual({ a: [25], b: [50] });
  });
});

describe("the words of a mark", () => {
  it("names hours and the longest", () => {
    const [mark] = lineMarks([hours("a", "2026-10-05", 250)], [{ dayKey: "2026-10-05", sessionIds: ["a"] }]).get(
      lineKey("a", "2026-10-05"),
    )!;
    expect(lineMarkPhrase(mark, "Velvet Static")).toEqual({
      before: "You passed two hundred fifty hours in ",
      em: "Velvet Static",
      after: ".",
    });
    expect(lineMarkPhrase({ kind: "longest_week" }, "Velvet Static")).toEqual({ before: "The longest session of the week." });
  });
});
