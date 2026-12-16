// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { MINUTE_MS } from "@/lib/constants";
import { estimateMonthPlay } from "@/test/play-estimates";
import { at, session } from "@/test/sessions";
import type { GameStatusChange, Session } from "@/lib/types";
import { gameName } from "@/lib/words";
import { monthName, monthRecap, monthSentence, recapForPage, recapMonthOf } from "./month-recap";
import type { Phrase } from "./sentences";
import { monthStats } from "./stats";

/** 3 October 2026, 20:30, the third day of the month after September. */
const NOW = new Date(2026, 9, 3, 20, 30);
const TITLES: Record<string, string> = { a: "Wild Ante", b: "Kessler Line", c: "Velvet Static" };
const titleOf = (gameId: string) => gameName(TITLES[gameId]);

/** The recap of September 2026, or of `month` of it, January as 0, as of `NOW`. */
function recapOf(
  sessions: Session[],
  {
    month = 8,
    hidden = [],
    changes = [],
    leads,
  }: { month?: number; hidden?: string[]; changes?: GameStatusChange[]; leads?: (gameId: string) => boolean } = {},
) {
  const stats = monthStats(2026, month, estimateMonthPlay(sessions, 2026, month + 1, NOW.getTime()));
  return monthRecap({
    stats,
    statusChanges: changes,
    named: (gameId) => gameId in TITLES && !hidden.includes(gameId),
    leads,
    now: NOW,
  });
}

const text = (phrase: Phrase) => `${phrase.before}${phrase.em ?? ""}${phrase.after ?? ""}`;

/** Evenings of September, a game a day, and one played in August first. */
const SEPTEMBER = [
  session(at(2026, 8, 30, 20, 0), 30, { game_id: "a" }),
  session(at(2026, 9, 2, 20, 0), 120, { game_id: "a" }),
  session(at(2026, 9, 3, 19, 0), 180, { game_id: "a" }),
  session(at(2026, 9, 9, 18, 0), 60, { game_id: "b" }),
  session(at(2026, 9, 12, 20, 30), 90, { game_id: "a" }),
];

describe("recapMonthOf", () => {
  it("recaps on first seven days", () => {
    expect(recapMonthOf("2026-12-01")).toEqual({ year: 2026, month: 10 });
    expect(recapMonthOf("2026-12-07")).toEqual({ year: 2026, month: 10 });
    expect(recapMonthOf("2026-12-08")).toBeNull();
    expect(recapMonthOf("2026-12-31")).toBeNull();
  });

  it("recaps December in January", () => {
    expect(recapMonthOf("2027-01-03")).toEqual({ year: 2026, month: 11 });
    // A short month before, and a day of a clock change.
    expect(recapMonthOf("2026-03-01")).toEqual({ year: 2026, month: 1 });
    expect(recapMonthOf("2026-03-29")).toBeNull();
  });
});

describe("monthSentence", () => {
  it("says nothing was played", () => {
    expect(text(monthSentence(recapOf([]), titleOf, NOW))).toBe("Nothing played in September.");
    expect(text(monthSentence(recapOf([], { month: 9 }), titleOf, NOW))).toBe("Nothing played this month yet.");
  });

  it("names another year's month", () => {
    expect(monthName(2025, 10, NOW)).toBe("November 2025");
    expect(monthName(2026, 10, NOW)).toBe("November");
  });

  it("leads with the top game", () => {
    const recap = recapOf(SEPTEMBER);
    expect(text(monthSentence(recap, titleOf, NOW))).toBe(
      "Seven hours on four days. Wild Ante led with six hours of active play on three of them, mostly in the evening.",
    );
    expect(recap.game).toMatchObject({ gameId: "a", days: 3, part: "evening" });
  });

  it("all of it in one game", () => {
    const recap = recapOf(SEPTEMBER.filter((each) => each.game_id === "a"));
    expect(text(monthSentence(recap, titleOf, NOW))).toBe(
      "Six hours on three days. All of it in Wild Ante, mostly in the evening.",
    );
  });

  it("leaves out an unclear part", () => {
    // A morning, an afternoon and an evening of the same length.
    const recap = recapOf([
      session(at(2026, 8, 30, 20, 0), 30, { game_id: "b" }),
      session(at(2026, 9, 5, 9, 0), 60, { game_id: "a" }),
      session(at(2026, 9, 6, 14, 0), 60, { game_id: "a" }),
      session(at(2026, 9, 7, 19, 0), 30, { game_id: "b" }),
      session(at(2026, 9, 8, 19, 0), 60, { game_id: "a" }),
    ]);
    expect(recap.game?.part).toBeNull();
    expect(text(monthSentence(recap, titleOf, NOW))).toMatch(/ led with three hours of active play on three of them\.$/);
  });

  it("names no hidden top game", () => {
    const recap = recapOf(SEPTEMBER, { hidden: ["a"] });
    expect(recap.game).toBeNull();
    expect(text(monthSentence(recap, titleOf, NOW))).toBe("Seven hours on four days, across two games.");
  });

  it("names hidden top game where asked", () => {
    // As Stats does, which names hidden games everywhere else, while its lists still leave them out.
    const recap = recapOf([...SEPTEMBER, session(at(2026, 9, 14, 20, 0), 30, { game_id: "c" })], {
      hidden: ["a", "c"],
      leads: () => true,
    });
    expect(recap.game?.gameId).toBe("a");
    expect(recap.newGames.map((each) => each.gameId)).toEqual(["b"]);
    expect(text(monthSentence(recap, titleOf, NOW))).toMatch(/\. Wild Ante led with /);
  });

  it("counts first month from start", () => {
    // Vaultime began counting on 19 September, so nothing in it is new.
    const recap = recapOf([
      session(at(2026, 9, 19, 20, 0), 60, { game_id: "a" }),
      session(at(2026, 9, 25, 20, 0), 60, { game_id: "b" }),
    ]);
    expect(recap.startedOn).toEqual(new Date(2026, 8, 19));
    expect(recap.daysOfMonth).toBe(12);
    expect(recap.newGames).toEqual([]);
    expect(text(monthSentence(recap, titleOf, NOW))).toMatch(
      /^Two hours on two days since Vaultime began counting on 19 September\. /,
    );
  });
});

describe("recapForPage", () => {
  it("names games by the library", () => {
    // The game played most is hidden, the other one shown, and a removed game is in neither.
    const stats = monthStats(2026, 8, estimateMonthPlay(SEPTEMBER, 2026, 9, NOW.getTime()));
    const looks = new Map([
      ["a", { game: { is_hidden: true } }],
      ["b", { game: { is_hidden: false } }],
    ]);
    const journal = recapForPage(stats, { looks, statusChanges: [], now: NOW });
    expect(journal.game).toBeNull();
    expect(journal.newGames.map((each) => each.gameId)).toEqual(["b"]);
    const onStats = recapForPage(stats, { looks, statusChanges: [], now: NOW, namesHiddenTop: true });
    expect(onStats.game?.gameId).toBe("a");
    expect(onStats.newGames.map((each) => each.gameId)).toEqual(["b"]);
    looks.delete("a");
    expect(recapForPage(stats, { looks, statusChanges: [], now: NOW, namesHiddenTop: true }).game).toBeNull();
  });
});

describe("monthRecap", () => {
  it("names only games it may", () => {
    // A game first played in September, and one that is no longer known.
    const recap = recapOf([
      ...SEPTEMBER,
      session(at(2026, 9, 20, 20, 0), 45, { game_id: "c" }),
      session(at(2026, 9, 21, 20, 0), 300, { game_id: "removed" }),
    ]);
    expect(recap.newGames.map((each) => each.gameId)).toEqual(["b", "c"]);
    // The longest session is the removed game's, which no fact names.
    expect(recap.longest).toBeNull();
    expect(recap.gamesCount).toBe(4);
  });

  it("finishes inside the month", () => {
    const change = (gameId: string, status: GameStatusChange["status"], day: number, month = 9): GameStatusChange => ({
      id: `${gameId}-${status}-${month}-${day}`,
      game_id: gameId,
      status,
      changed_at: at(2026, month, day, 21, 0),
    });
    const recap = recapOf(SEPTEMBER, {
      changes: [
        change("a", "finished", 12),
        // Cleared again, so it takes the finish back.
        change("b", "finished", 10),
        change("b", "none", 11),
        change("c", "finished", 2, 10),
      ],
    });
    expect(recap.finished).toEqual([{ gameId: "a", at: new Date(2026, 8, 12, 21, 0) }]);
  });

  it("knows this month runs on", () => {
    expect(recapOf([], { month: 9 })).toMatchObject({ current: true, daysOfMonth: 3 });
    expect(recapOf(SEPTEMBER)).toMatchObject({ current: false, daysOfMonth: 30, playedMs: 450 * MINUTE_MS });
  });
});
