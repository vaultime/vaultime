// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS, MINUTE_MS, SHARE_FORMATS, SHARE_TOP_GAMES } from "@/lib/constants";
import { phraseString } from "@/test/phrases";
import { monthStats, yearStats } from "@/lib/stats";
import { estimateMonthPlay, estimateYearPlay } from "@/test/play-estimates";
import { at, session } from "@/test/sessions";
import type { Session } from "@/lib/types";
import { markColors, tintForTitle } from "@/lib/game-tint";
import { parseOklchList } from "@/lib/color";
import {
  barParts,
  buildShareCard,
  calendarGrid,
  cardCalendarGrid,
  gamesFor,
  previewScale,
  SHARE_FORMAT_IDS,
  shareChoices,
  shareFileName,
  stackBlocks,
  topGameNote,
  type ShareGameInfo,
  type ShareOptions,
} from "./share-card";

const now = new Date(2026, 8, 30, 21, 0);

const GAMES: Record<string, ShareGameInfo> = {
  a: { title: "Elden Ring", hidden: false, cover: "data:image/png;base64,a", colors: [{ hue: 80, chroma: 0.08 }] },
  b: { title: "Hades II", hidden: false, cover: null, colors: [{ hue: 150, chroma: 0.1 }] },
  c: { title: "Balatro", hidden: false, cover: "data:image/png;base64,c", colors: [] },
  d: { title: "Secret Game", hidden: true, cover: "data:image/png;base64,d", colors: [{ hue: 10, chroma: 0.1 }] },
  e: { title: "Celeste", hidden: false, cover: null, colors: [{ hue: 330, chroma: 0.1 }] },
  f: { title: "Outer Wilds", hidden: false, cover: null, colors: [{ hue: 40, chroma: 0.1 }] },
  g: { title: "Stardew Valley", hidden: false, cover: null, colors: [{ hue: 110, chroma: 0.1 }] },
};

/** Evenings of play: each game gets `hours` of sessions on days from 1 March on. */
function evenings(plan: [gameId: string, hours: number][]): Session[] {
  const sessions: Session[] = [];
  let day = 1;
  for (const [gameId, hours] of plan) {
    for (let hour = 0; hour < hours; hour += 1) {
      sessions.push(session(at(2026, 3, day, 20, 0), 60, { id: `${gameId}-${day}`, game_id: gameId }));
      day += 1;
    }
  }
  return sessions;
}

function cardFor(sessions: Session[], options: Partial<ShareOptions> = {}, pcName: string | null = "Desktop") {
  return buildShareCard({
    stats: yearStats(2026, estimateYearPlay(sessions, 2026, now.getTime())),

    gameInfo: (gameId) => GAMES[gameId],
    pcName,
    accentHues: [293],
    options: { showGames: true, showPcName: true, mode: "dark", ...options },
    now,
  });
}

/** Two weekend evenings in March, in Celeste. */
const SESSIONS_OF_QUIET = [
  session(at(2026, 2, 7, 20), 90, { id: "one", game_id: "e" }),
  session(at(2026, 2, 8, 20), 30, { id: "two", game_id: "e" }),
];

describe("shareChoices", () => {
  const stats = yearStats(
    2026,
    estimateYearPlay(evenings([["a", 5], ["d", 4], ["b", 3], ["c", 2], ["e", 1]]), 2026, now.getTime()),
  );
  const titles = (count: number, leftOff: string[] = []) =>
    shareChoices(stats, (gameId) => GAMES[gameId], count, new Set(leftOff)).map(
      (choice) => `${choice.title}${choice.left ? " (left off)" : ""}`,
    );

  it("lists most active games first", () => {
    // Only the games the card names, never a hidden one.
    expect(titles(3)).toEqual(["Elden Ring", "Hades II", "Balatro"]);
  });

  it("keeps left-off game in place", () => {
    // The next game moves up to fill the card.
    expect(titles(3, ["b"])).toEqual(["Elden Ring", "Hades II (left off)", "Balatro", "Celeste"]);
  });

  it("stops when games run out", () => {
    expect(titles(5, ["a"])).toEqual(["Elden Ring (left off)", "Hades II", "Balatro", "Celeste"]);
  });
});

const year = evenings([
  ["d", 9],
  ["a", 8],
  ["b", 6],
  ["c", 5],
  ["e", 4],
  ["f", 3],
  ["g", 2],
]);

describe("buildShareCard", () => {
  it("shows nothing without play", () => {
    expect(cardFor([])).toBeNull();
    // A session whose time was all taken out is no play.
    expect(cardFor([session(at(2026, 3, 1, 20), 60, { record_runtime_ms: 0, record_active_ms: 0 })])).toBeNull();
  });

  it("names most active games", () => {
    // A hidden game is never named.
    const card = cardFor(year)!;
    expect(card.games.map((game) => game.title)).toEqual(["Elden Ring", "Hades II", "Balatro", "Celeste", "Outer Wilds"]);
    expect(card.games[0].share).toBeCloseTo(8 / 37);
    // The hidden game still counts in the totals, as everywhere.
    expect(card.activeMs).toBe(37 * HOUR_MS);
    expect(card.playedMs).toBe(37 * HOUR_MS);
    expect(card.gamesCount).toBe(7);
    // The hidden game played most, so the card never speaks of its part.
    expect(card.topShare).toBeNull();
    expect(JSON.stringify(card)).not.toContain("Secret Game");
    for (const format of SHARE_FORMAT_IDS) {
      expect(gamesFor(card, format)).toHaveLength(SHARE_TOP_GAMES[format]);
    }
  });

  it("splits side-by-side games within bar", () => {
    // Two games ran at once, so each takes half the active time.
    const sessions = [
      session(at(2026, 3, 1, 20), 120, { id: "elden", game_id: "a" }),
      session(at(2026, 3, 1, 20), 120, { id: "hades", game_id: "b" }),
    ];
    const card = cardFor(sessions)!;
    expect(card.activeMs).toBe(2 * HOUR_MS);
    expect(card.games.map((game) => game.share)).toEqual([0.5, 0.5]);
    // The note says the part its half of the bar shows.
    expect(card.topShare).toBe(0.5);
    expect(topGameNote(card, card.games)).toBe("The game you played most took 50 % of your active time.");
  });

  it("draws other games as one", () => {
    expect(barParts([{ gameId: "a", share: 0.5 }, { gameId: "b", share: 0.25 }], 200)).toEqual([
      { gameId: "a", left: 0, width: 100 },
      { gameId: "b", left: 100, width: 50 },
      { gameId: null, left: 150, width: 50 },
    ]);
    // Games that take all of it leave no part for others.
    expect(barParts([{ gameId: "a", share: 0.5 }, { gameId: "b", share: 0.5 }], 200)).toHaveLength(2);
  });

  it("no note without active play", () => {
    const idle = session(at(2026, 3, 1, 20), 120, { id: "idle", game_id: "a", record_active_ms: 0, record_idle_ms: 120 * MINUTE_MS });
    const card = cardFor([idle], { showGames: false })!;
    expect(card.activeMs).toBe(0);
    expect(topGameNote(card, card.games)).toBeNull();
    // A year of one hidden game leaves no game in color to speak of.
    const hidden = cardFor([session(at(2026, 3, 1, 20), 60, { id: "secret", game_id: "d" })], { showGames: false })!;
    expect(topGameNote(hidden, hidden.games)).toBeNull();
  });

  it("says all for one game", () => {
    const card = cardFor([session(at(2026, 3, 1, 20), 60, { id: "elden", game_id: "a" })], { showGames: false })!;
    expect(topGameNote(card, card.games)).toBe("All of your active time was in the one game you played.");
  });

  it("speaks of no hidden top game", () => {
    // The hidden game played most, so the note reads only the games in color.
    const card = cardFor(year, { showGames: false })!;
    expect(card.topShare).toBeNull();
    const shown = card.games.reduce((sum, game) => sum + game.share, 0);
    expect(topGameNote(card, card.games)).toBe(
      `The games in color took ${Math.round(shown * 100)} % of your active time.`,
    );
  });

  it("names the stats page's top game", () => {
    // Elden Ring ran longest, but Hades took more of the active time beside it.
    const sessions = [
      session(at(2026, 3, 1, 20), 180, { id: "elden", game_id: "a", record_active_ms: 60 * MINUTE_MS, record_idle_ms: 120 * MINUTE_MS }),
      session(at(2026, 3, 1, 20), 120, { id: "hades", game_id: "b" }),
    ];
    const stats = yearStats(2026, estimateYearPlay(sessions, 2026, now.getTime()));
    expect(stats.games[0].gameId).toBe("a");
    expect(stats.topGame?.gameId).toBe("b");
    expect(cardFor(sessions)!.games[0].gameId).toBe("b");
  });

  it("gives games marks and hues", () => {
    // A game without a cover gets a hue for its typeset one.
    const card = cardFor(year)!;
    const [elden, hades, balatro] = card.games;
    expect(elden.marks.length).toBeGreaterThan(0);
    expect(hades.hue).toBe(150);
    // Grey art keeps its cover and gets no hue.
    expect(balatro.hue).toBeNull();
    expect(balatro.cover).toBe(GAMES.c.cover);
  });

  it("keeps colors beside a removed game", () => {
    // A game no longer in the library takes the colors the stats page gives it.
    const sessions = evenings([["a", 5], ["gone", 3], ["b", 2]]);
    const card = buildShareCard({
      stats: yearStats(2026, estimateYearPlay(sessions, 2026, now.getTime())),
      gameInfo: (gameId) => GAMES[gameId],
      pcName: null,
      accentHues: [293],
      options: { showGames: true, showPcName: false, mode: "dark" },
      now,
    })!;
    const marks = markColors([GAMES.a.colors, tintForTitle("").colors, GAMES.b.colors], [293], "dark");
    const [elden, hades] = card.games;
    expect(elden.marks[0]).toEqual(parseOklchList(marks[0].fill)[0]);
    expect(hades.marks[0]).toEqual(parseOklchList(marks[2].fill)[0]);
  });

  it("names shown top game only", () => {
    // The sentence never says a hidden game led.
    // The hidden game played most, so no game may be said to have led.
    expect(cardFor(year)!.sentence.em).not.toBe("Elden Ring");
    const visibleTop = cardFor(year.filter((entry) => entry.game_id !== "d"))!;
    expect(phraseString(visibleTop.sentence)).toContain("Elden Ring");
  });

  it("private games show no titles", () => {
    // Covers stay off too, while the split of the time shows.
    const sessions = year.filter((entry) => entry.game_id !== "d");
    const card = cardFor(sessions, { showGames: false })!;
    expect(card.games.every((game) => game.title === null && game.cover === null)).toBe(true);
    expect(card.longestSession?.title).toBeNull();
    for (const info of Object.values(GAMES)) expect(phraseString(card.sentence)).not.toContain(info.title);
    // The split of the time still shows.
    expect(card.games[0].share).toBeGreaterThan(0);
  });

  it("names PC only when asked", () => {
    expect(cardFor(year)!.pcName).toBe("Desktop");
    expect(cardFor(year, { showPcName: false })!.pcName).toBeNull();
    expect(cardFor(year, {}, "  ")!.pcName).toBeNull();
  });

  it("reads little play as quiet", () => {
    const card = cardFor(SESSIONS_OF_QUIET)!;
    expect(card.games.map((game) => game.title)).toEqual(["Celeste"]);
    expect(card.daysPlayed).toBe(2);
    expect(card.longestStreakDays).toBe(2);
    expect(card.busiestMonth).toEqual({ month: 1, playedMs: 120 * MINUTE_MS });
    expect(card.longestSession).toEqual({ runtimeMs: 90 * MINUTE_MS, title: "Celeste" });
    // A year still running is never called quiet, the year once over is.
    expect(phraseString(card.sentence)).toBe("A year so far of two days, all of it in Celeste.");
    const later = new Date(2027, 0, 5);
    const over = buildShareCard({
      stats: yearStats(2026, estimateYearPlay(SESSIONS_OF_QUIET, 2026, later.getTime())),
      gameInfo: (gameId) => GAMES[gameId],
      pcName: null,
      accentHues: [293],
      options: { showGames: true, showPcName: false, mode: "dark" },
      now: later,
    })!;
    expect(phraseString(over.sentence)).toBe("A quiet year of two days, all of it in Celeste.");
  });

  it("busiest month counts time played", () => {
    // August all active, September longer with less of it active.
    const card = cardFor([
      session(at(2026, 8, 5, 20), 120, { id: "august", game_id: "e" }),
      session(at(2026, 9, 5, 20), 150, {
        id: "september",
        game_id: "e",
        record_active_ms: 100 * MINUTE_MS,
        record_idle_ms: 50 * MINUTE_MS,
      }),
    ])!;
    expect(card.busiestMonth).toEqual({ month: 8, playedMs: 150 * MINUTE_MS });
  });

  it("lights days by time played", () => {
    // Time with a game running counts, and days to come stay dark.
    const card = cardFor([
      session(at(2026, 1, 1, 10), 20, { id: "short" }),
      session(at(2026, 1, 2, 10), 300, { id: "long" }),
    ])!;
    expect(card.days).toHaveLength(365);
    expect(card.days.slice(0, 3)).toEqual([1, 5, 0]);
    // Today, 30 September, is day 273 and counts. 1 October is still to come.
    expect(card.days[272]).toBe(0);
    expect(card.days[273]).toBe(-1);
    expect(card.daysOfPeriod).toBe(273);
  });
});

describe("a month's card", () => {
  /** The card of `month` of 2026, January as 0, as of `at`, 30 September, 21:00 unless given. */
  function monthCard(sessions: Session[], month = 8, at = now) {
    return buildShareCard({
      stats: monthStats(2026, month, estimateMonthPlay(sessions, 2026, month + 1, at.getTime())),
      gameInfo: (gameId) => GAMES[gameId],
      pcName: null,
      accentHues: [293],
      options: { showGames: true, showPcName: false, mode: "dark" },
      now: at,
    });
  }
  const SEPTEMBER = [
    session(at(2026, 8, 20, 20), 60, { id: "august", game_id: "a" }),
    session(at(2026, 9, 1, 20), 120, { id: "first", game_id: "a" }),
    session(at(2026, 9, 7, 19), 200, { id: "long", game_id: "b" }),
    session(at(2026, 9, 29, 20), 30, { id: "late", game_id: "a" }),
  ];

  it("names the month so far", () => {
    const card = monthCard(SEPTEMBER)!;
    expect([card.title, card.month, card.current]).toEqual(["September", 8, true]);
    expect(card.daysOfPeriod).toBe(30);
    expect(card.busiestMonth).toBeNull();
    expect(card.longestSession?.runtimeMs).toBe(200 * MINUTE_MS);
    // August, the first month of the history, counts from its first day with play, the 20th.
    expect(monthCard(SEPTEMBER, 7)!).toMatchObject({ title: "August", current: false, daysOfPeriod: 12 });
    // A month of another year names it.
    expect(monthCard(SEPTEMBER, 8, new Date(2027, 0, 5))!.title).toBe("September 2026");
  });

  it("lights each day of month", () => {
    // A row of days from the first, today the last of them.
    const september = monthCard(SEPTEMBER)!;
    expect(september.days).toHaveLength(30);
    expect(september.days[0]).toBeGreaterThan(0);
    expect(september.days[1]).toBe(0);
    expect(september.days.every((level) => level >= 0)).toBe(true);
    expect(monthCard([session(at(2026, 8, 20, 20), 60, { id: "august", game_id: "a" })], 9)).toBeNull();
  });

  it("labels the month's Mondays", () => {
    // 1 September 2026 is a Tuesday, so its Mondays are the 7th, 14th, 21st and 28th.
    const grid = cardCalendarGrid({ year: 2026, month: 8 }, 600);
    expect(grid.columns).toBe(30);
    expect(grid.pitch).toBeCloseTo(20);
    expect(grid.height).toBe(grid.cell);
    expect(grid.places[29]).toEqual({ column: 29, row: 0 });
    expect(grid.labels).toEqual([
      { column: 6, text: "7" },
      { column: 13, text: "14" },
      { column: 20, text: "21" },
      { column: 27, text: "28" },
    ]);
    expect(cardCalendarGrid({ year: 2026, month: null }, 1060).labels).toHaveLength(12);
  });

  it("names no hidden top game", () => {
    const card = monthCard([
      session(at(2026, 8, 20, 20), 60, { id: "august", game_id: "a" }),
      session(at(2026, 9, 2, 20), 300, { id: "secret", game_id: "d" }),
      session(at(2026, 9, 3, 20), 60, { id: "seen", game_id: "a" }),
    ])!;
    expect(card.topShare).toBeNull();
    expect(phraseString(card.sentence)).not.toContain("Secret Game");
    expect(card.games.map((game) => game.title)).toEqual(["Elden Ring"]);
  });

  it("counts first month from start", () => {
    // The history begins on 19 September, so the days before it are blank, as days to come are.
    const card = monthCard([session(at(2026, 9, 19, 20), 60, { id: "first", game_id: "a" })])!;
    expect(card.daysOfPeriod).toBe(12);
    expect(card.days.slice(0, 18)).toEqual(Array(18).fill(-1));
    expect(card.days[18]).toBeGreaterThan(0);
    expect(card.days.slice(19, 30)).toEqual(Array(11).fill(0));
  });
});

describe("card layout", () => {
  it("puts days into weeks", () => {
    // Monday is on top of each week.
    // 1 January 2026 is a Thursday, 31 December too.
    const grid = calendarGrid(2026, 1060);
    expect(grid.columns).toBe(53);
    expect(grid.pitch).toBeCloseTo(20);
    expect(grid.cell).toBeLessThan(grid.pitch);
    expect(grid.places[0]).toEqual({ column: 0, row: 3 });
    expect(grid.places[364]).toEqual({ column: 52, row: 3 });
    expect(grid.labels).toHaveLength(12);
    expect(grid.labels[0]).toEqual({ column: 0, text: "Jan" });
    // A leap year has a day more.
    expect(calendarGrid(2024, 1060).places).toHaveLength(366);
  });

  it("spreads leftover space between blocks", () => {
    // Blocks that may grow take their share first.
    const placed = stackBlocks([{ height: 100 }, { height: 100, maxHeight: 150 }, { height: 50 }], 0, 500, 20);
    expect(placed.map((block) => block.height)).toEqual([100, 150, 50]);
    // 500 - 250 - 40 of gaps leaves 210, 50 of it grown, 160 spread over two gaps.
    expect(placed.map((block) => block.top)).toEqual([0, 200, 450]);
    expect(placed[2].top + placed[2].height).toBe(500);
  });

  it("keeps blocks top or centered", () => {
    const blocks = [{ height: 100 }, { height: 100 }];
    expect(stackBlocks(blocks, 10, 410, 20, "start").map((block) => block.top)).toEqual([10, 130]);
    expect(stackBlocks(blocks, 10, 410, 20, "center").map((block) => block.top)).toEqual([100, 220]);
    expect(stackBlocks([{ height: 100 }], 0, 300, 20).map((block) => block.top)).toEqual([100]);
  });

  it("blocks never overlap", () => {
    // The blocks are taller than the room they get.
    const placed = stackBlocks([{ height: 300 }, { height: 300 }], 0, 400, 20);
    expect(placed[1].top).toBe(placed[0].top + 300 + 20);
  });

  it("scales preview down, never up", () => {
    expect(previewScale("wide", 600, 600)).toBeCloseTo(0.5);
    expect(previewScale("story", 1000, 960)).toBeCloseTo(0.5);
    expect(previewScale("square", 5000, 5000)).toBe(1);
    for (const format of SHARE_FORMAT_IDS) {
      const scale = previewScale(format, 700, 520);
      expect(SHARE_FORMATS[format].width * scale).toBeLessThanOrEqual(700);
      expect(SHARE_FORMATS[format].height * scale).toBeLessThanOrEqual(520);
    }
  });

  it("names the file after the year", () => {
    expect(shareFileName(2026)).toBe("vaultime-2026.png");
    expect(shareFileName(2026, 10)).toBe("vaultime-2026-11.png");
  });
});
