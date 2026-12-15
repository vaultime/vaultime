// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { MINUTE_MS } from "@/lib/constants";
import { estimateAllTimePlay, estimateMonthPlay, estimateYearPlay } from "@/test/play-estimates";
import { at, session } from "@/test/sessions";
import type { Session, YearPlay } from "@/lib/types";
import {
  allTimeStats,
  daysOfMonthSoFar,
  daysSoFar,
  heatLevel,
  monthKey,
  monthStats,
  parseMonthKey,
  shapeOf,
  yearStats,
} from "./stats";

const now = new Date(2026, 8, 30, 21, 0);

/** The stats of `year` with the totals the core would give for `sessions`. */
function statsFor(sessions: Session[], year = 2026, play: Partial<YearPlay> = {}) {
  return yearStats(year, { ...estimateYearPlay(sessions, year, now.getTime()), ...play });
}

describe("allTimeStats", () => {
  it("counts years from first play", () => {
    // A year without play in between counts as nothing.
    const sessions = [
      session(at(2024, 6, 1, 20, 0), 60, { game_id: "a" }),
      session(at(2026, 3, 2, 20, 0), 120, { game_id: "b" }),
      session(at(2026, 3, 3, 20, 0), 30, { game_id: "a" }),
    ];
    const stats = allTimeStats(estimateAllTimePlay(sessions, now.getTime()), now);
    expect(stats.firstDay).toEqual(new Date(2024, 5, 1));
    expect(stats.years.map((year) => year.year)).toEqual([2024, 2025, 2026]);
    expect(stats.years.map((year) => year.play.activeMs / MINUTE_MS)).toEqual([60, 0, 150]);
    expect(stats.sessionsCount).toBe(3);
    expect(stats.games.map((game) => [game.gameId, game.sessionsCount])).toEqual([
      ["b", 1],
      ["a", 2],
    ]);
  });

  it("only this year without play", () => {
    // It has no first day either.
    const stats = allTimeStats(estimateAllTimePlay([], now.getTime()), now);
    expect(stats.firstDay).toBeNull();
    expect(stats.years.map((year) => year.year)).toEqual([2026]);
    expect(stats.sessionsCount).toBe(0);
  });
});

describe("yearStats", () => {
  it("counts time when it happened", () => {
    // Sessions count in the year they started.
    const stats = statsFor([
      session(at(2026, 3, 2, 20, 0), 60, { game_id: "a" }),
      // 23:30 to 01:00: an hour of it falls into the new year.
      session(at(2025, 12, 31, 23, 30), 90, { game_id: "b" }),
      session(at(2026, 3, 2, 20, 30), 60, { game_id: "b" }),
    ]);
    expect(stats.sessionsCount).toBe(2);
    expect(stats.games.reduce((sum, game) => sum + game.runtimeMs, 0)).toBe(180 * MINUTE_MS);
    expect(stats.playedMs).toBe(150 * MINUTE_MS);
    expect(stats.months[0].activeMs).toBe(60 * MINUTE_MS);
    // The half hour both ran counts once.
    expect(stats.months[2].activeMs).toBe(90 * MINUTE_MS);
    expect(stats.months[2].games.map((game) => game.gameId)).toEqual(["a", "b"]);
    expect(stats.games.map((game) => game.gameId)).toEqual(["b", "a"]);
    expect(stats.games.map((game) => game.sessionsCount)).toEqual([1, 1]);
  });

  it("names games of month once", () => {
    // Each game carries the time of all its days.
    const stats = statsFor([
      session(at(2026, 3, 2, 20, 0), 60, { game_id: "a" }),
      session(at(2026, 3, 9, 20, 0), 30, { game_id: "a" }),
      session(at(2026, 3, 10, 20, 0), 45, { game_id: "b" }),
    ]);
    expect(stats.months[2].games.map((game) => [game.gameId, game.activeMs / MINUTE_MS])).toEqual([
      ["a", 90],
      ["b", 45],
    ]);
  });

  it("brightens day by time played", () => {
    // The time played counts as the journal counts the day.
    const stats = statsFor([], 2026, {
      played_days: [{ bucket: "2026-03-02", played_ms: 90 * MINUTE_MS, active_ms: 90 * MINUTE_MS, idle_ms: 0 }],
    });
    expect(stats.played.get("2026-03-02")).toBe(90 * MINUTE_MS);
    expect(heatLevel(stats.played.get("2026-03-02") ?? 0)).toBe(3);
    expect(heatLevel(stats.played.get("2026-03-03") ?? 0)).toBe(0);
  });

  it("spreads active time over hours", () => {
    // Monday 2 March, 20:30 to 22:30.
    const stats = statsFor([session(at(2026, 3, 2, 20, 30), 120)]);
    const monday = stats.weekClock[0];
    expect(monday[20]).toBe(30 * MINUTE_MS);
    expect(monday[21]).toBe(60 * MINUTE_MS);
    expect(monday[22]).toBe(30 * MINUTE_MS);
    expect(stats.weekClock.flat().reduce((sum, ms) => sum + ms, 0)).toBe(120 * MINUTE_MS);
  });

  it("midnight play reaches next weekday", () => {
    // Sunday 1 March, 23:30 to Monday 00:30.
    const stats = statsFor([session(at(2026, 3, 1, 23, 30), 60)]);
    expect(stats.weekClock[6][23]).toBe(30 * MINUTE_MS);
    expect(stats.weekClock[0][0]).toBe(30 * MINUTE_MS);
  });

  it("counts games side by side once", () => {
    const minutes = (played: number, active: number) => ({
      played_ms: played * MINUTE_MS,
      active_ms: active * MINUTE_MS,
      idle_ms: (played - active) * MINUTE_MS,
    });
    const game = (bucket: string, gameId: string, runtime: number, active = runtime) => ({
      bucket,
      game_id: gameId,
      runtime_ms: runtime * MINUTE_MS,
      active_ms: active * MINUTE_MS,
      idle_ms: (runtime - active) * MINUTE_MS,
    });
    // B ran for 90 minutes, 30 of them idle, and A was played through the hour B was played.
    const stats = statsFor([], 2026, {
      ...minutes(90, 60),
      played_days: [{ bucket: "2026-03-02", ...minutes(90, 60) }],
      days: [game("2026-03-02", "a", 60), game("2026-03-02", "b", 90, 60)],
      periods: [{ bucket: "2026-03", ...minutes(90, 60) }],
      period_games: [game("2026-03", "a", 60), game("2026-03", "b", 90, 60)],
      week: [{ bucket: "0-20", ...minutes(60, 60) }],
      games: [
        { game_id: "b", runtime_ms: 90 * MINUTE_MS, active_ms: 60 * MINUTE_MS, idle_ms: 30 * MINUTE_MS },
        { game_id: "a", runtime_ms: 60 * MINUTE_MS, active_ms: 60 * MINUTE_MS, idle_ms: 0 },
      ],
    });
    expect([stats.playedMs, stats.activeMs, stats.idleMs]).toEqual([90, 60, 30].map((each) => each * MINUTE_MS));
    expect(stats.months[2]).toMatchObject({ runtimeMs: 90 * MINUTE_MS, activeMs: 60 * MINUTE_MS });
    expect(stats.months[2].games.map((each) => each.gameId)).toEqual(["b", "a"]);
    expect(stats.days.get("2026-03-02")).toMatchObject({ runtimeMs: 90 * MINUTE_MS, idleMs: 30 * MINUTE_MS });
    expect(stats.weekClock[0][20]).toBe(60 * MINUTE_MS);
    expect(stats.games.map((each) => [each.gameId, each.runtimeMs / MINUTE_MS])).toEqual([
      ["b", 90],
      ["a", 60],
    ]);
  });

  it("takes time, streaks from core", () => {
    const stats = statsFor([], 2026, {
      played_ms: 150 * MINUTE_MS,
      days_played: 6,
      longest_streak: { days: 3, start: "2026-03-01", end: "2026-03-03" },
      current_streak: 2,
    });
    expect(stats.playedMs).toBe(150 * MINUTE_MS);
    expect(stats.daysPlayed).toBe(6);
    expect(stats.longestStreak?.days).toBe(3);
    expect(stats.longestStreak?.start).toEqual(new Date(2026, 2, 1));
    expect(stats.longestStreak?.end).toEqual(new Date(2026, 2, 3));
    expect(stats.currentStreak).toBe(2);
  });

  it("takes session lengths from core", () => {
    // The longest session comes from the core too.
    const sessions = [10, 45, 90, 200, 300].map((minutes, index) =>
      session(at(2026, 4, 1 + index, 20, 0), minutes, { id: `s${index}` }),
    );
    const stats = statsFor(sessions, 2026, { session_lengths: [1, 1, 1, 1, 1], longest_session: sessions[2] });
    expect(stats.shapes).toEqual({ quick: 1, short: 1, plain: 1, long: 1, marathon: 1 });
    expect(stats.longest?.id).toBe("s2");
  });
});

describe("monthStats", () => {
  it("counts month like year", () => {
    // 23:30 on 30 September to 00:30: half of it falls into October.
    const sessions = [
      session(at(2026, 8, 20, 20, 0), 60, { game_id: "a" }),
      session(at(2026, 9, 2, 20, 0), 90, { game_id: "b" }),
      session(at(2026, 9, 30, 23, 30), 60, { game_id: "a" }),
    ];
    const stats = monthStats(2026, 8, estimateMonthPlay(sessions, 2026, 9, new Date(2026, 9, 1, 2, 0).getTime()));
    expect([stats.year, stats.month]).toEqual([2026, 8]);
    expect(stats.playedMs).toBe(120 * MINUTE_MS);
    expect(stats.daysPlayed).toBe(2);
    expect(stats.newGames).toEqual([{ gameId: "b", at: new Date(2026, 8, 2, 20, 0) }]);
    // The history began in August.
    expect(stats.beganOn).toBeNull();
    const august = monthStats(2026, 7, estimateMonthPlay(sessions, 2026, 8, new Date(2026, 9, 1, 2, 0).getTime()));
    expect(august.beganOn).toEqual(new Date(2026, 7, 20));
    expect(stats.topGameHours[20]).toBe(60 * MINUTE_MS);
    expect(stats.topGameHours).toHaveLength(24);
  });

  it("leaves hours empty without play", () => {
    const stats = monthStats(2026, 8, estimateMonthPlay([], 2026, 9, now.getTime()));
    expect(stats.topGameHours).toEqual([]);
    expect(stats.beganOn).toBeNull();
  });
});

describe("helpers", () => {
  it("names session lengths at their limits", () => {
    expect(shapeOf(session(at(2026, 1, 1), 19))).toBe("quick");
    expect(shapeOf(session(at(2026, 1, 1), 20))).toBe("short");
    expect(shapeOf(session(at(2026, 1, 1), 240))).toBe("marathon");
  });

  it("counts year days so far", () => {
    expect(daysSoFar(2025, now)).toBe(365);
    expect(daysSoFar(2024, now)).toBe(366);
    expect(daysSoFar(2026, now)).toBe(273);
  });

  it("keys months both ways", () => {
    expect(monthKey(2026, 10)).toBe("2026-11");
    expect(monthKey(2026, 12)).toBe("2027-01");
    expect(monthKey(2026, -1)).toBe("2025-12");
    expect(parseMonthKey("2026-11")).toEqual({ year: 2026, month: 10 });
    for (const key of ["2026-13", "2026-00", "2026-1", "november", "", null]) expect(parseMonthKey(key)).toBeNull();
    // A year of four digits, which a date holds as it is.
    expect(parseMonthKey("1000-01")).toEqual({ year: 1000, month: 0 });
    for (const key of ["0099-05", "0999-12", "10000-01", "-2026-11", "+2026-11"]) expect(parseMonthKey(key)).toBeNull();
  });

  it("counts month days so far", () => {
    // Today, 30 September, counts. February 2028 has 29 days.
    expect(daysOfMonthSoFar(2026, 8, now)).toBe(30);
    expect(daysOfMonthSoFar(2026, 9, now)).toBe(0);
    expect(daysOfMonthSoFar(2026, 7, now)).toBe(31);
    expect(daysOfMonthSoFar(2028, 1, new Date(2028, 2, 3))).toBe(29);
    expect(daysOfMonthSoFar(2026, 8, new Date(2026, 8, 3, 0, 5))).toBe(3);
    // A history that begins on 19 September counts from that day.
    expect(daysOfMonthSoFar(2026, 8, now, new Date(2026, 8, 19))).toBe(12);
    expect(daysOfMonthSoFar(2026, 8, now, new Date(2026, 7, 19))).toBe(30);
  });
});
