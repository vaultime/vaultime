// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";
import { HOUR_MS, MINUTE_MS } from "@/lib/constants";
import type { LedgerReport, NextHourMark } from "@/lib/types";
import { phraseString } from "@/test/phrases";
import {
  gamePlaytime,
  lastPlayedLine,
  launcherPlaytime,
  ledgerSentence,
  libraryPlaytime,
  noSessionsYet,
  sideBySideSentence,
  statusSentence,
  weekSentence,
} from "./sentences";

/** The next hour mark of a game with `playedMs`, as the core sends it, for marks up to a hundred hours. */
function nextOf(playedMs: number): NextHourMark {
  const marks = [0, 10, 25, 50, 100];
  const at = marks.findIndex((hours) => hours * HOUR_MS > playedMs);
  return { hours: marks[at], from_hours: marks[at - 1], left_ms: marks[at] * HOUR_MS - playedMs };
}

describe("libraryPlaytime", () => {
  it("puts the week in italics", () => {
    expect(libraryPlaytime(142 * HOUR_MS, 11 * HOUR_MS)).toEqual({
      before: "One hundred forty-two hours so far, ",
      em: "eleven",
      after: " of them this past week.",
    });
  });

  it("handles short and brand new totals", () => {
    expect(libraryPlaytime(5 * HOUR_MS, 5 * HOUR_MS).before).toBe("Five hours so far, all of them this past week.");
    expect(libraryPlaytime(3 * HOUR_MS, 0).before).toBe("Three hours so far.");
    expect(libraryPlaytime(30 * MINUTE_MS, 0).before).toBe("Thirty minutes so far.");
    expect(libraryPlaytime(10_000, 0).before).toBe("The clock has just started.");
  });

  it("tells distance to next mark", () => {
    // Only a mark that is close gets a line.
    expect(libraryPlaytime(92 * HOUR_MS, 0, nextOf(92 * HOUR_MS)).before).toBe(
      "Ninety-two hours so far. A hundred hours is eight hours away.",
    );
    expect(libraryPlaytime(92 * HOUR_MS, 4 * HOUR_MS, nextOf(92 * HOUR_MS)).after).toBe(
      " of them this past week. A hundred hours is eight hours away.",
    );
    expect(libraryPlaytime(88 * HOUR_MS, 0, nextOf(88 * HOUR_MS)).before).toBe("Eighty-eight hours so far.");
    expect(libraryPlaytime(70 * HOUR_MS, 0, nextOf(70 * HOUR_MS)).before).toBe("Seventy hours so far.");
  });
});

describe("launcherPlaytime", () => {
  it("names top game, earlier count", () => {
    // The launcher's count from before Vaultime gets a sentence of its own.
    expect(
      launcherPlaytime("through Steam", 212 * HOUR_MS, { title: "Elden Ring", ms: 150 * HOUR_MS }, { launcher: "Steam", ms: 90 * HOUR_MS }),
    ).toEqual({
      before: "Two hundred twelve hours through Steam, most of it in ",
      em: "Elden Ring",
      after: ". Steam counted ninety hours before Vaultime.",
    });
    expect(launcherPlaytime("through GOG", 3 * HOUR_MS, { title: "Celeste", ms: 3 * HOUR_MS }, null)).toEqual({
      before: "Three hours through GOG, all of it in ",
      em: "Celeste",
      after: ".",
    });
  });

  it("leaves out minor game", () => {
    // The game holds half the time or less.
    expect(launcherPlaytime("in games found in folders", 10 * HOUR_MS, { title: "Celeste", ms: 5 * HOUR_MS }, null)).toEqual({
      before: "Ten hours in games found in folders.",
    });
  });

  it("says nothing played yet", () => {
    expect(launcherPlaytime("through Epic Games", 0, null, null).before).toBe("Nothing played through Epic Games yet.");
    expect(launcherPlaytime("through Steam", 0, null, { launcher: "Steam", ms: 2 * HOUR_MS }).before).toBe(
      "Nothing played through Steam yet. Steam counted two hours before Vaultime.",
    );
  });
});

describe("gamePlaytime", () => {
  /** Runtime by hour of the day, `minutes` in each of `hours`. */
  function byHour(minutes: number, ...hours: number[]): number[] {
    return Array.from({ length: 24 }, (_, hour) => (hours.includes(hour) ? minutes * MINUTE_MS : 0));
  }

  it("names a clear habit", () => {
    expect(gamePlaytime({ runtimeMs: 6 * HOUR_MS, sessionsCount: 3 }, byHour(180, 19, 20))).toEqual({
      before: "Six hours across three sessions. You mostly play it ",
      em: "in the evening",
      after: ".",
    });
  });

  it("goes by when time fell", () => {
    // Started in the evening but mostly played past 22:00.
    const late = byHour(10, 21).map((ms, hour) => ms + (hour === 23 || hour === 0 ? 2 * HOUR_MS : 0));
    expect(gamePlaytime({ runtimeMs: 4 * HOUR_MS, sessionsCount: 3 }, late).em).toBe(
      "late at night",
    );
  });

  it("skips unclear or sparse habit", () => {
    // No hours lead, or the game has too few sessions.
    expect(gamePlaytime({ runtimeMs: 2 * HOUR_MS, sessionsCount: 3 }, byHour(40, 9, 14, 20))).toEqual({
      before: "Two hours across three sessions.",
    });
    expect(gamePlaytime({ runtimeMs: HOUR_MS, sessionsCount: 1 }, byHour(60, 20))).toEqual({
      before: "One hour in one session.",
    });
  });

  it("tells how unplayed game counts", () => {
    // It says so only where this device counts the game.
    expect(gamePlaytime({ runtimeMs: 0, sessionsCount: 0 }, [])).toEqual({
      before: "Not played yet. Start it however you usually do and the clock starts on its own.",
    });
    // A game of another device, or one without a program to watch.
    expect(gamePlaytime({ runtimeMs: 0, sessionsCount: 0 }, [], false)).toEqual({ before: "Not played yet." });
  });

  it("says when sessions come in", () => {
    expect(noSessionsYet(true)).toBe("No sessions yet. They appear here as soon as you play.");
    // Only other devices play it.
    expect(noSessionsYet(false)).toBe("No sessions yet.");
  });
});

describe("gamePlaytime on a phone", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
    // The next file would otherwise import the copy built for a phone.
    vi.resetModules();
  });

  it("usage history counts unplayed game", async () => {
    vi.resetModules();
    vi.stubEnv("TAURI_ENV_PLATFORM", "android");
    const phone = await import("./sentences");
    expect(phone.gamePlaytime({ runtimeMs: 0, sessionsCount: 0 }, [])).toEqual({
      before: "Not played yet. Vaultime counts it from the usage history of this device once you play it.",
    });
    expect(phone.gamePlaytime({ runtimeMs: 0, sessionsCount: 0 }, [], false)).toEqual({ before: "Not played yet." });
  });

  it("says next read brings sessions", async () => {
    vi.resetModules();
    vi.stubEnv("TAURI_ENV_PLATFORM", "android");
    const phone = await import("./sentences");
    expect(phone.noSessionsYet(true)).toBe(
      "No sessions yet. They appear here when you come back to Vaultime after you play.",
    );
    expect(phone.noSessionsYet(false)).toBe("No sessions yet.");
  });
});

describe("weekSentence", () => {
  it("sums up the week", () => {
    expect(
      weekSentence({
        sessionsCount: 9,
        runtimeMs: 11 * HOUR_MS + 20 * MINUTE_MS,
        longestDay: "Saturday",
        daysPlayed: 4,
        current: true,
      }),
    ).toEqual({
      before: "Nine sessions, eleven hours and twenty minutes in all. ",
      em: "Saturday",
      after: " was the longest day.",
    });
  });

  it("handles single day, empty week", () => {
    expect(
      weekSentence({ sessionsCount: 1, runtimeMs: 40 * MINUTE_MS, longestDay: "Friday", daysPlayed: 1, current: false }),
    ).toEqual({ before: "One session, forty minutes in all. All of it on ", em: "Friday", after: "." });
    expect(
      weekSentence({ sessionsCount: 0, runtimeMs: 0, longestDay: null, daysPlayed: 0, current: false }).before,
    ).toBe("Nothing played that week.");
  });

  it("reads differently from week to week", () => {
    const week = {
      sessionsCount: 9,
      runtimeMs: 10 * HOUR_MS,
      longestDay: "Saturday",
      daysPlayed: 4,
      topTitle: "Balatro",
      topShare: 0.7,
      gamesCount: 3,
      current: false,
    };
    expect(phraseString(weekSentence({ ...week, weekNumber: 1 }))).toBe(
      "Ten hours over nine sessions. Saturday was the longest day.",
    );
    expect(weekSentence({ ...week, weekNumber: 2 })).toEqual({
      before: "Nine sessions, ten hours in all. Most of it went to ",
      em: "Balatro",
      after: ".",
    });
    expect(phraseString(weekSentence({ ...week, weekNumber: 2, topShare: 0.5 }))).toBe(
      "Nine sessions, ten hours in all. Saturday was the longest day.",
    );
    expect(phraseString(weekSentence({ ...week, weekNumber: 3, gamesCount: 1 }))).toBe(
      "Ten hours over nine sessions. All of it in Balatro.",
    );
    expect(phraseString(weekSentence({ ...week, sessionsCount: 1, daysPlayed: 1, weekNumber: 1 }))).toBe(
      "Ten hours in one session. All of it on Saturday.",
    );
  });

  it("counts another week's session apart", () => {
    const week = { runtimeMs: 5 * HOUR_MS, longestDay: "Monday", daysPlayed: 2, carriedOver: 1, current: false };
    expect(phraseString(weekSentence({ ...week, sessionsCount: 2, weekNumber: 2 }))).toBe(
      "Two sessions and part of one from another week, five hours in all. Monday was the longest day.",
    );
    expect(phraseString(weekSentence({ ...week, sessionsCount: 2, weekNumber: 1 }))).toBe(
      "Five hours over two sessions and part of one from another week. Monday was the longest day.",
    );
    expect(phraseString(weekSentence({ ...week, sessionsCount: 0, runtimeMs: 110 * MINUTE_MS, daysPlayed: 1 }))).toBe(
      "One hour and fifty minutes from part of a session that began in another week. All of it on Monday.",
    );
  });
});

describe("lastPlayedLine", () => {
  it("fits relative day into sentence", () => {
    const now = Date.now();
    expect(lastPlayedLine(null)).toBe("Not played yet");
    expect(lastPlayedLine(new Date(now - 12 * MINUTE_MS).toISOString())).toBe("Last played 12 min ago");
  });
});

describe("statusSentence", () => {
  it("writes status changes with playtime", () => {
    expect(statusSentence("finished", "Hades II", 42 * HOUR_MS, "a")).toEqual({
      before: "You finished ",
      em: "Hades II",
      after: " after forty-two hours.",
    });
    expect(statusSentence("dropped", "Celeste", 3 * HOUR_MS, "a").after).toBe(" down after three hours.");
    expect(statusSentence("finished", "Celeste", 0, "a").after).toBe(".");
    expect(statusSentence("backlog", "Outer Wilds", 0, "a")).toEqual({ before: "", em: "Outer Wilds", after: " went on your list." });
  });

  it("varies on hold by change", () => {
    // Each change keeps its wording, and a game not played yet names no time.
    const ids = ["a", "b", "c", "d", "e", "f"];
    const lines = ids.map((id) => statusSentence("on_hold", "Hades II", 42 * HOUR_MS, id));
    expect(new Set(lines.map((line) => line.before + line.after)).size).toBe(3);
    expect(statusSentence("on_hold", "Hades II", 42 * HOUR_MS, "a")).toEqual(lines[0]);
    for (const line of lines) expect(line.em).toBe("Hades II");
    expect(lines.map((line) => line.after)).toContain(" on hold after forty-two hours.");
    expect(lines.map((line) => line.after)).toContain(" aside for later, forty-two hours in.");
    expect(lines.map((line) => line.after)).toContain(" after forty-two hours, to pick up again later.");
    const fresh = ids.map((id) => statusSentence("on_hold", "Hades II", 0, id).after ?? "");
    expect(new Set(fresh)).toEqual(new Set([" on hold.", " aside for later.", " for later."]));
  });
});

describe("sideBySideSentence", () => {
  const titles: Record<string, string> = { a: "League of Legends", b: "Teamfight Tactics", c: "Balatro", d: "Celeste" };
  const titleOf = (gameId: string) => titles[gameId];
  const group = { ms: 115 * MINUTE_MS, alongside: null, most_at_once: 2 };

  it("puts two games side by side", () => {
    expect(sideBySideSentence({ ...group, game_ids: ["a", "b"] }, titleOf)).toBe(
      "League of Legends and Teamfight Tactics ran side by side for 1h 55m.",
    );
  });

  it("leads with game running throughout", () => {
    expect(sideBySideSentence({ ...group, game_ids: ["a", "b", "c"], alongside: "a", most_at_once: 3 }, titleOf)).toBe(
      "League of Legends ran alongside Teamfight Tactics and Balatro for 1h 55m.",
    );
  });

  it("says how many at once", () => {
    // No game ran through all of it.
    expect(sideBySideSentence({ ...group, game_ids: ["a", "b", "c"] }, titleOf)).toBe(
      "League of Legends, Teamfight Tactics and Balatro ran side by side, two at a time, for 1h 55m.",
    );
    expect(sideBySideSentence({ ...group, game_ids: ["a", "b", "c", "d"], most_at_once: 3 }, titleOf)).toBe(
      "League of Legends, Teamfight Tactics, Balatro and Celeste ran side by side, up to three at a time, for 1h 55m.",
    );
  });
});

describe("ledgerSentence", () => {
  const ledger: LedgerReport = {
    key_id: "key",
    began_at: null,
    entries: 10,
    covered_sessions: 4,
    missing_sessions: 0,
    broken: false,
    goes_on: true,
  };

  it("says how much the ledger covers", () => {
    expect(ledgerSentence(ledger)).toBe("It covers all 4 sessions, and none is missing.");
    expect(ledgerSentence({ ...ledger, covered_sessions: 1 })).toBe("It covers your one session, and none is missing.");
    expect(ledgerSentence({ ...ledger, covered_sessions: 0 })).toBe("No sessions yet.");
  });

  it("names what went missing or changed", () => {
    expect(ledgerSentence({ ...ledger, missing_sessions: 1 })).toBe(
      "One session in the ledger is gone from the history without a note that you removed it.",
    );
    expect(ledgerSentence({ ...ledger, missing_sessions: 2 })).toContain("2 sessions in the ledger are gone");
    expect(ledgerSentence({ ...ledger, broken: true })).toContain("changed outside Vaultime");
    expect(ledgerSentence({ ...ledger, broken: true })).toContain("went on under a new key");
    expect(ledgerSentence({ ...ledger, broken: true, goes_on: false })).not.toContain("new key");
  });
});
