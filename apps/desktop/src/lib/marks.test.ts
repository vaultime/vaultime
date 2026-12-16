// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import type { Milestone, Session } from "@/lib/types";
import {
  heroMark,
  lineKey,
  lineMarkPhrase,
  lineMarks,
  markWords,
  nextProgress,
  marksBySession,
  passedNextMark,
  watchNextMarks,
  type LineMark,
} from "./marks";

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

describe("the next mark while a game runs", () => {
  /** A session of `gameId` that counted `minutes`, open while `open`. */
  const session = (id: string, gameId: string, minutes: number, open = true) =>
    ({ id, game_id: gameId, ended_at_wall: open ? null : "2026-10-13T20:00:00Z", counted_runtime_ms: minutes * 60_000 }) as Session;
  const marks = { hades: { reached: [], next: { hours: 10, from_hours: 0, left_ms: 5 * 60_000 } } };

  it("waits for the time it needs", () => {
    const watch = watchNextMarks([session("a", "hades", 60), session("old", "hades", 90, false)], marks);
    expect(passedNextMark(watch, [session("a", "hades", 64)])).toBe(false);
    expect(passedNextMark(watch, [session("a", "hades", 65)])).toBe(true);
  });

  it("counts linked copies once", () => {
    // The list and the poll give a linked install's session the game it shows as, and the
    // core counts two installs running together once, so their minutes do not add up.
    const watch = watchNextMarks([session("a", "hades", 60), session("b", "hades", 10)], marks);
    expect(passedNextMark(watch, [session("a", "hades", 64), session("b", "hades", 14)])).toBe(false);
    expect(passedNextMark(watch, [session("a", "hades", 65), session("b", "hades", 15)])).toBe(true);
    // One that ran on alone takes the game there by itself.
    expect(passedNextMark(watch, [session("a", "hades", 62), session("b", "hades", 15)])).toBe(true);
    // A session the load did not hold waits for the reload its start brings.
    expect(passedNextMark(watch, [session("c", "hades", 30)])).toBe(false);
  });
});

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

describe("the header's mark", () => {
  // Wednesday 14 October 2026, in the evening.
  const now = new Date(2026, 9, 14, 20, 0);
  const of = (reached: Milestone[], leftMs = 50 * HOUR_MS) => ({
    reached,
    next: { hours: 250, from_hours: 100, left_ms: leftMs },
  });

  it("keeps to the last seven days", () => {
    expect(heroMark(of([hours("a", "2026-10-08", 100)]), now)?.text).toBe("You passed a hundred hours on Thursday.");
    expect(heroMark(of([hours("a", "2026-10-07", 100)]), now)).toBeNull();
  });

  it("says today and yesterday", () => {
    expect(heroMark(of([hours("a", "2026-10-14", 100)]), now)?.text).toBe("You passed a hundred hours today.");
    const finished: Milestone = { game_id: "game", session_id: null, day: "2026-10-13", what: { kind: "finished", played_ms: 183 * HOUR_MS } };
    expect(heroMark(of([finished]), now)?.text).toBe("Finished yesterday, after one hundred eighty-three hours.");
  });

  it("takes the newest mark", () => {
    const record: Milestone = { game_id: "game", session_id: "b", day: "2026-10-12", what: { kind: "longest_game", runtime_ms: 0, beaten_ms: 0 } };
    const found = heroMark(of([hours("a", "2026-10-10", 100), record]), now);
    expect(found).toEqual({ seal: { kind: "longest_game" }, text: "Your longest session of it yet, on Monday." });
  });

  it("takes the day's last mark", () => {
    // A long last session may pass a mark and set a record before the finish that day.
    const record: Milestone = { game_id: "game", session_id: "b", day: "2026-10-13", what: { kind: "longest_game", runtime_ms: 0, beaten_ms: 0 } };
    const finished: Milestone = { game_id: "game", session_id: null, day: "2026-10-13", what: { kind: "finished", played_ms: 183 * HOUR_MS } };
    expect(heroMark(of([hours("b", "2026-10-13", 100), record, finished]), now)?.seal).toEqual({ kind: "finished" });
    expect(heroMark(of([finished, hours("b", "2026-10-13", 100)]), now)?.seal).toEqual({ kind: "hours", hours: 100 });
    expect(heroMark(of([hours("b", "2026-10-13", 100), hours("b", "2026-10-13", 250)]), now)?.text).toBe(
      "You passed two hundred fifty hours yesterday.",
    );
  });

  it("tells a near mark", () => {
    // Eight hours from 250, more than four fifths of the way there.
    const near = heroMark(of([], 8 * HOUR_MS), now);
    expect(near?.text).toBe("Two hundred fifty hours is eight hours away.");
    expect(near?.seal).toMatchObject({ kind: "next", hours: 250 });
  });

  it("stays quiet otherwise", () => {
    const first: Milestone = { game_id: "game", session_id: "a", day: "2026-10-14", what: { kind: "first" } };
    expect(heroMark(of([first]), now)).toBeNull();
    expect(heroMark(undefined, now)).toBeNull();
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
