// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { SESSION_SHAPES, type SessionShape } from "@/lib/stats";
import { gameName } from "@/lib/words";
import { phraseString } from "@/test/phrases";
import {
  allTimeSentence,
  busiestMonthSentence,
  busiestYearSentence,
  rhythmSentence,
  shapesSentence,
  shareSentence,
  streakSentence,
  yearSentence,
} from "./year-sentences";

describe("stats sentences", () => {
  const year = { daysPlayed: 90, top: { partMs: 61 * HOUR_MS, active: true }, gamesCount: 7, year: 2026, current: true };

  it("sums up year and leader", () => {
    expect(yearSentence({ ...year, playedMs: 212 * HOUR_MS, topTitle: gameName("Elden Ring") })).toEqual({
      before: "Two hundred twelve hours on ninety days. ",
      em: "Elden Ring",
      after: " led with sixty-one hours of active play.",
    });
    expect(yearSentence({ ...year, playedMs: 0, topTitle: null }).before).toBe("Nothing played this year yet.");
    expect(yearSentence({ ...year, playedMs: 0, topTitle: null, current: false }).before).toBe("Nothing played in 2026.");
  });

  it("capitalizes only at the start", () => {
    const removed = gameName(undefined);
    expect(yearSentence({ ...year, playedMs: 212 * HOUR_MS, topTitle: removed }).em).toBe("A removed game");
    expect(yearSentence({ ...year, playedMs: 212 * HOUR_MS, topTitle: removed, gamesCount: 1 }).em).toBe("a removed game");
  });

  it("quotes the ranked part", () => {
    const led = (top: { partMs: number; active: boolean }) =>
      yearSentence({ ...year, top, playedMs: 212 * HOUR_MS, topTitle: gameName("Elden Ring") }).after;
    // Without active play the games rank by their part of the time played.
    expect(led({ partMs: 61 * HOUR_MS, active: false })).toBe(" led with sixty-one hours.");
    expect(led({ partMs: 30_000, active: true })).toBe(" led with less than a minute of active play.");
  });

  it("sums up all time", () => {
    // It counts from the first month with play.
    const all = { daysPlayed: 210, top: { partMs: 90 * HOUR_MS, active: true }, gamesCount: 7, since: new Date(2024, 2, 3) };
    expect(allTimeSentence({ ...all, playedMs: 400 * HOUR_MS, topTitle: gameName("Elden Ring") })).toEqual({
      before: "Four hundred hours on two hundred ten days since March 2024. ",
      em: "Elden Ring",
      after: " led with ninety hours of active play.",
    });
    expect(allTimeSentence({ ...all, playedMs: 3 * HOUR_MS, topTitle: gameName("Celeste"), gamesCount: 1 })).toEqual({
      before: "Three hours on two hundred ten days since March 2024. All of it in ",
      em: "Celeste",
      after: ".",
    });
    expect(allTimeSentence({ ...all, playedMs: 0, topTitle: null, since: null }).before).toBe("Nothing played yet.");
  });

  it("busiest year needs two years", () => {
    // Both years need play to compare.
    const play = (hours: number) => ({ activeMs: hours * HOUR_MS, idleMs: 0 });
    expect(
      busiestYearSentence([
        { year: 2024, play: play(20) },
        { year: 2025, play: play(300) },
        { year: 2026, play: play(120) },
      ]),
    ).toBe("2025 was your busiest year, three hundred hours.");
    expect(busiestYearSentence([{ year: 2026, play: play(120) }])).toBeNull();
    expect(
      busiestYearSentence([
        { year: 2025, play: play(0) },
        { year: 2026, play: play(120) },
      ]),
    ).toBeNull();
  });

  it("writes streaks within and across months", () => {
    const march = { days: 12, start: new Date(2026, 2, 3), end: new Date(2026, 2, 14) };
    expect(streakSentence(march, 4, true)).toBe(
      "Your longest streak was twelve days, 3 to 14 March. Right now you are on four days in a row.",
    );
    const turn = { days: 4, start: new Date(2026, 1, 27), end: new Date(2026, 2, 2) };
    expect(streakSentence(turn, 4, false)).toBe("Your longest streak was four days, 27 February to 2 March.");
    expect(streakSentence({ days: 1, start: new Date(2026, 0, 1), end: new Date(2026, 0, 1) }, 1, true)).toBe(
      "No two days in a row yet.",
    );
    // A year that is over waits for nothing.
    expect(streakSentence({ days: 1, start: new Date(2024, 0, 1), end: new Date(2024, 0, 1) }, 0, false)).toBe(
      "No two days in a row that year.",
    );
    expect(streakSentence(null, 0, false)).toBe("No days played that year.");
  });

  it("current streak from last month", () => {
    // Twenty days in a row on 3 November reach back into October.
    const november = { days: 3, start: new Date(2026, 10, 1), end: new Date(2026, 10, 3) };
    expect(streakSentence(november, 20, true, "month")).toBe(
      "Right now you are on twenty days in a row, reaching back before this month.",
    );
    expect(streakSentence(november, 20, false, "month")).toBe("Your longest streak was three days, 1 to 3 November.");
  });

  it("current streak from last year", () => {
    // On 3 January twenty days in a row reach back into December.
    const january = { days: 3, start: new Date(2026, 0, 1), end: new Date(2026, 0, 3) };
    const alone = "Right now you are on twenty days in a row, reaching back before this year.";
    expect(streakSentence(january, 20, true)).toBe(alone);
    expect(streakSentence({ days: 1, start: new Date(2026, 0, 1), end: new Date(2026, 0, 1) }, 20, true)).toBe(alone);
    // Nothing played yet on 1 January, while the streak counts up to yesterday.
    expect(streakSentence(null, 20, true)).toBe(alone);
    expect(streakSentence(january, 3, true)).toBe("Your longest streak was three days, 1 to 3 January. Right now you are on three days in a row.");
  });

  it("compares weekdays and weekends per day", () => {
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    // Five weekday evenings of an hour against two weekend afternoons of two hours.
    for (let day = 0; day < 5; day += 1) clock[day][20] = HOUR_MS;
    clock[5][14] = 2 * HOUR_MS;
    clock[6][14] = 2 * HOUR_MS;
    expect(rhythmSentence(clock)?.em).toBe("weekend afternoons");
    expect(rhythmSentence(clock.map((hours) => hours.map(() => 0)))).toBeNull();
  });

  it("sums up year for card", () => {
    // The same year always reads the same, while years read apart.
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    clock[5][14] = 2 * HOUR_MS;
    const base = { topTitle: "Elden Ring", topShare: 0.6, gamesCount: 4, daysPlayed: 90, weekClock: clock };
    const lines = new Set([2024, 2025, 2026, 2027, 2028, 2029].map((year) => phraseString(shareSentence({ ...base, current: false, year }))));
    expect(lines.size).toBeGreaterThan(1);
    for (const line of lines) expect(line).toMatch(/Elden Ring/);
    for (const line of lines) expect(line).toMatch(/weekend afternoons/i);
    expect(shareSentence({ ...base, current: false, year: 2026 })).toEqual(shareSentence({ ...base, current: false, year: 2026 }));
    expect(phraseString(shareSentence({ ...base, current: false, gamesCount: 1, year: 2026 }))).toBe(
      "A year of weekend afternoons, all of it in Elden Ring.",
    );
    // Without titles the time of the week leads.
    const untitled = phraseString(shareSentence({ ...base, current: false, topTitle: null, year: 2026 }));
    expect(untitled).not.toContain("Elden Ring");
    expect(untitled).toMatch(/four games/i);
    expect(phraseString(shareSentence({ ...base, current: false, topTitle: null, daysPlayed: 3, year: 2026 }))).toBe(
      "A quiet year of three days across four games.",
    );
  });

  it("current year is never quiet", () => {
    // Early in January a few days are all the year holds so far.
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    clock[5][14] = 2 * HOUR_MS;
    const base = { year: 2026, current: true, topTitle: null, topShare: 0, gamesCount: 2, daysPlayed: 3, weekClock: clock };
    expect(phraseString(shareSentence(base))).toBe("A year so far of three days across two games.");
    expect(phraseString(shareSentence({ ...base, current: false }))).toBe("A quiet year of three days across two games.");
    // Without active time there is no rhythm to tell, however many days.
    const idle = { ...base, daysPlayed: 90, weekClock: clock.map((hours) => hours.map(() => 0)) };
    expect(phraseString(shareSentence(idle))).toBe("A year so far of ninety days across two games.");
  });

  it("words a month for card", () => {
    // The same month always reads the same, and months read apart.
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    clock[5][14] = 2 * HOUR_MS;
    const base = { year: 2026, current: false, topTitle: "Elden Ring", topShare: 0.6, gamesCount: 4, daysPlayed: 12, weekClock: clock };
    const lines = new Set(Array.from({ length: 12 }, (_, month) => phraseString(shareSentence({ ...base, month }))));
    expect(lines.size).toBeGreaterThan(1);
    for (const line of lines) expect(line).not.toMatch(/year/);
    expect(phraseString(shareSentence({ ...base, month: 10, gamesCount: 1 }))).toBe(
      "A month of weekend afternoons, all of it in Elden Ring.",
    );
    expect(shareSentence({ ...base, month: 10 })).toEqual(shareSentence({ ...base, month: 10 }));
  });

  it("quiet month under four days", () => {
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    clock[5][14] = 2 * HOUR_MS;
    const base = { year: 2026, month: 10, current: false, topTitle: null, topShare: 0, gamesCount: 2, weekClock: clock };
    expect(phraseString(shareSentence({ ...base, daysPlayed: 3 }))).toBe("A quiet month of three days across two games.");
    // A month still running is a month so far.
    expect(phraseString(shareSentence({ ...base, current: true, daysPlayed: 3 }))).toBe(
      "A month so far of three days across two games.",
    );
    expect(phraseString(shareSentence({ ...base, daysPlayed: 4 }))).not.toMatch(/quiet/);
    // A year of four days is still a quiet one.
    expect(phraseString(shareSentence({ ...base, month: null, daysPlayed: 4 }))).toMatch(/^A quiet year/);
  });

  it("says mostly in past half", () => {
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    clock[5][14] = 2 * HOUR_MS;
    const base = { topTitle: "Elden Ring", gamesCount: 4, daysPlayed: 90, weekClock: clock };
    const lines = (topShare: number) =>
      [2024, 2025, 2026, 2027, 2028, 2029].map((year) => phraseString(shareSentence({ ...base, current: false, topShare, year })));
    // Half of it is a tie, not most of it.
    expect(lines(0.5).some((line) => line.includes("mostly in"))).toBe(false);
    expect(lines(0.6).some((line) => line.includes("mostly in"))).toBe(true);
    expect(phraseString(shareSentence({ ...base, current: false, topShare: 0.5, daysPlayed: 3, year: 2026 }))).toBe(
      "A quiet year of three days across four games, led by Elden Ring.",
    );
    expect(phraseString(shareSentence({ ...base, current: false, topShare: 0.6, daysPlayed: 3, year: 2026 }))).toBe(
      "A quiet year of three days, most of it in Elden Ring.",
    );
  });

  it("names busiest month, common session", () => {
    const months = Array.from({ length: 12 }, (_, index) => ({ activeMs: index === 9 ? 31 * HOUR_MS : HOUR_MS, idleMs: 0 }));
    expect(busiestMonthSentence(months, 2026)).toBe("October was your busiest month, thirty-one hours.");
    expect(shapesSentence({ quick: 2, short: 3, plain: 9, long: 4, marathon: 1 })).toBe(
      "Your most common session was one to two hours.",
    );
    expect(shapesSentence({ quick: 0, short: 0, plain: 0, long: 0, marathon: 0 })).toBeNull();
    expect(busiestMonthSentence(months.map(() => ({ activeMs: 0, idleMs: 0 })), 2026)).toBeNull();
  });

  it("names each session length", () => {
    const only = (shape: SessionShape) =>
      shapesSentence({ quick: 0, short: 0, plain: 0, long: 0, marathon: 0, [shape]: 1 });
    expect(SESSION_SHAPES.map(only)).toEqual([
      "Your most common session was a quick look under twenty minutes.",
      "Your most common session was a short one under an hour.",
      "Your most common session was one to two hours.",
      "Your most common session was a long one of two to four hours.",
      "Your most common session was a marathon of four hours or more.",
    ]);
  });
});
