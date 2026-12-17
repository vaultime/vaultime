// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { DAYS_PER_WEEK } from "@/lib/constants";
import { toDayKey } from "@/lib/time";
import { at, session } from "@/test/sessions";
import type { DayShare, JournalWeekPlay, StripPart, WeekStatusChange } from "@/lib/types";
import {
  entryId,
  journalDays,
  jumpEntry,
  leadingShare,
  linesOfDays,
  longestSession,
  weekStart,
  weeksBack,
  type JournalDay,
} from "./week";

// A Wednesday. The week runs from Monday 5 October.
const NOW = new Date(2026, 9, 7, 12, 0);

function change(changedAt: string, status: WeekStatusChange["status"]): WeekStatusChange {
  return { id: `change-${changedAt}`, game_id: "game-1", status, changed_at: changedAt, played_before_ms: 0 };
}

const EMPTY_WEEK: JournalWeekPlay = {
  milestones: [],
  days: [],
  shares: {},
  games: [],
  played_ms: 0,
  split: [],
  top_game: null,
  sessions_count: 0,
  days_played: 0,
  longest_day: null,
  carried_over: 0,
  status_changes: [],
  copies: {},
  own_copies: {},
  corrects: {},
  sessions: [],
  before: {},
  first_start: null,
};

describe("longestSession", () => {
  const day = (sessionIds: string[]): JournalDay => ({
    start: new Date(2026, 9, 5),
    sessionIds,
    parts: [],
    runs: [],
    groups: [],
    changes: [],
    playedMs: 0,
  });
  const byId = (...sessions: ReturnType<typeof session>[]) => new Map(sessions.map((each) => [each.id, each]));

  it("names longest finished session", () => {
    // Of two that ran as long, the earlier one wins.
    const short = session(at(2026, 10, 5, 18), 40, { id: "short" });
    const first = session(at(2026, 10, 5, 20), 90, { id: "first" });
    const second = session(at(2026, 10, 6, 20), 90, { id: "second" });
    const running = session(at(2026, 10, 7, 10), 300, { id: "running", ended_at_wall: null });
    const sessions = byId(short, first, second, running);
    expect(longestSession([day(["second", "running"]), day(["short", "first"])], sessions)).toBe("first");
  });

  it("smaller id breaks a tie", () => {
    // Two sessions of the same length began at the same time.
    const start = at(2026, 10, 5, 20);
    const sessions = byId(
      session(start, 90, { id: "b" }),
      session(start, 90, { id: "a" }),
      session(at(2026, 10, 6, 20), 40, { id: "c" }),
    );
    expect(longestSession([day(["b", "a", "c"])], sessions)).toBe("a");
    expect(longestSession([day(["a", "b", "c"])], sessions)).toBe("a");
  });

  it("weighs the time each counts", () => {
    // The copy read longest leaves most of its time to another copy.
    const copy = session(at(2026, 10, 5, 18), 120, { id: "copy", counted_runtime_ms: 30 * 60_000 });
    const evening = session(at(2026, 10, 6, 20), 90, { id: "evening" });
    const short = session(at(2026, 10, 7, 9), 40, { id: "short" });
    expect(longestSession([day(["copy", "evening", "short"])], byId(copy, evening, short))).toBe("evening");
  });

  it("names none among few sessions", () => {
    const sessions = byId(session(at(2026, 10, 5, 18), 40, { id: "a" }), session(at(2026, 10, 5, 20), 90, { id: "b" }));
    expect(longestSession([day(["a", "b"])], sessions)).toBeNull();
  });

  it("passes over one left running", () => {
    // It is one of the three a week needs, but a played evening wins.
    const idle = { counted_active_ms: 20 * 60_000, counted_idle_ms: 520 * 60_000 };
    const night = session(at(2026, 10, 5, 23), 540, { id: "night", ...idle });
    const sessions = byId(night, session(at(2026, 10, 6, 18), 40, { id: "a" }), session(at(2026, 10, 7, 9), 90, { id: "b" }));
    expect(longestSession([day(["night", "a", "b"])], sessions)).toBe("b");
    const nights = ["x", "y", "z"].map((id) => ({ ...night, id }));
    expect(longestSession([day(["x", "y", "z"])], byId(...nights))).toBeNull();
  });

  it("passes over a Suspicious one", () => {
    // Its length is in doubt, so it neither counts nor wins.
    const doubtful = session(at(2026, 10, 5, 12), 300, { id: "doubtful", integrity_status: "suspicious" });
    const sessions = byId(doubtful, session(at(2026, 10, 5, 18), 40, { id: "a" }), session(at(2026, 10, 5, 20), 90, { id: "b" }));
    expect(longestSession([day(["doubtful", "a", "b"])], sessions)).toBeNull();
    sessions.set("c", session(at(2026, 10, 5, 22), 60, { id: "c" }));
    expect(longestSession([day(["doubtful", "a", "b", "c"])], sessions)).toBe("b");
  });

  it("waits for one open elsewhere", () => {
    // The laptop's session shows up to its last event until its end comes.
    const open = session(at(2026, 10, 5, 12), 300, { id: "open", still_running_on: "laptop" });
    const sessions = byId(open, session(at(2026, 10, 5, 18), 40, { id: "a" }), session(at(2026, 10, 5, 20), 90, { id: "b" }));
    expect(longestSession([day(["open", "a", "b"])], sessions)).toBeNull();
  });

  it("counts only sessions that are play", () => {
    // A launcher that stepped aside for all of its time is no play.
    const launcher = session(at(2026, 10, 5, 17), 30, { id: "launcher", set_aside_ms: 30 * 60_000 });
    const sessions = byId(launcher, session(at(2026, 10, 5, 18), 40, { id: "a" }), session(at(2026, 10, 5, 20), 90, { id: "b" }));
    expect(longestSession([day(["launcher", "a", "b"])], sessions)).toBeNull();
  });
});

describe("linesOfDays", () => {
  it("skips lines without time there", () => {
    // Both ran on from Monday, only one counts time on Tuesday.
    const part = (id: string): StripPart => ({ session_id: id, game_id: "game-1", start_ms: 0, end_ms: 0, open_start: true, open_end: false });
    const tuesday: JournalDay = {
      start: new Date(2026, 9, 6),
      sessionIds: ["c"],
      parts: [part("a"), part("b")],
      runs: [],
      groups: [],
      changes: [],
      playedMs: 0,
    };
    const sessions = new Map(["a", "b", "c"].map((id) => [id, session(at(2026, 10, 5, 23), 60, { id })]));
    const counted = { day: "2026-10-06", start_ms: 0, end_ms: 0, runtime_ms: 1, from_before: true, into_next: false } as DayShare;
    const sharesOf = (id: string) => (id === "a" ? [counted] : []);
    expect(linesOfDays([tuesday], sessions, sharesOf)).toEqual([{ dayKey: "2026-10-06", sessionIds: ["a", "c"] }]);
  });
});

describe("weekStart", () => {
  it("finds Monday of each week", () => {
    // A step of minus one goes back a week.
    expect(weekStart(0, NOW)).toEqual(new Date(2026, 9, 5));
    expect(weekStart(-1, NOW)).toEqual(new Date(2026, 8, 28));
  });
});

describe("journalDays", () => {
  it("keeps core days, newest first", () => {
    // Status changes land on their own day, which adds one where none was.
    const week: JournalWeekPlay = {
      ...EMPTY_WEEK,
      days: [
        { day: "2026-10-06", played_ms: 1, session_ids: [], parts: [], runs: [], side_by_side: [] },
        { day: "2026-10-05", played_ms: 2, session_ids: ["late"], parts: [], runs: [], side_by_side: [] },
      ],
      status_changes: [change(at(2026, 10, 6, 20, 0), "finished"), change(at(2026, 10, 7, 9, 0), "playing")],
    };
    const days = journalDays(week);
    expect(days.map((day) => toDayKey(day.start))).toEqual(["2026-10-07", "2026-10-06", "2026-10-05"]);
    expect(days[0].changes.map((each) => each.status)).toEqual(["playing"]);
    expect(days[0].parts).toEqual([]);
    expect(days[1].changes.map((each) => each.status)).toEqual(["finished"]);
    expect(days[2].sessionIds).toEqual(["late"]);
    expect(days[2].start).toEqual(new Date(2026, 9, 5));
  });
});

describe("jumpEntry", () => {
  const week: JournalWeekPlay = {
    ...EMPTY_WEEK,
    days: [{ day: "2026-10-05", played_ms: 1, session_ids: ["line"], parts: [], runs: [], side_by_side: [] }],
    copies: { line: ["copy"] },
  };

  it("finds line of folded copy", () => {
    // The copy began on Sunday, a day before the line it folds into.
    expect(jumpEntry(week, journalDays(week), "copy", "2026-10-04")).toEqual({
      id: entryId("line", "2026-10-05"),
      sessionId: "line",
    });
  });

  it("keeps a line's own entry", () => {
    expect(jumpEntry(week, journalDays(week), "line", "2026-10-05")).toEqual({
      id: entryId("line", "2026-10-05"),
      sessionId: "line",
    });
  });
});

describe("weeksBack", () => {
  it("is 0 for this week", () => {
    // Also for no day or a day it cannot read.
    expect(weeksBack(null)).toBe(0);
    expect(weeksBack("soon")).toBe(0);
    expect(weeksBack(toDayKey(new Date()))).toBe(0);
  });

  it("counts weeks back, never forward", () => {
    const today = new Date();
    const weeksAway = (weeks: number) =>
      toDayKey(new Date(today.getFullYear(), today.getMonth(), today.getDate() + weeks * DAYS_PER_WEEK));
    expect(weeksBack(weeksAway(-1))).toBe(-1);
    expect(weeksBack(weeksAway(-3))).toBe(-3);
    expect(weeksBack(weeksAway(1))).toBe(0);
  });
});

describe("leadingShare", () => {
  it("reads the top game's part", () => {
    const game = (id: string, minutes: number) => ({
      game_id: id,
      runtime_ms: minutes * 60_000,
      active_ms: minutes * 60_000,
      idle_ms: 0,
    });
    // Two games through the same hour: each took half of it.
    expect(leadingShare({ split: [game("a", 30), game("b", 30)], played_ms: 60 * 60_000 })).toBe(0.5);
    expect(leadingShare({ split: [], played_ms: 0 })).toBe(0);
  });
});
