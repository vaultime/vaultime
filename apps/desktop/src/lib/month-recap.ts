// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The recap of a month, worked out from the stats page's month, so it counts
// play exactly as the page does, in the voice of Year in games.

import { MINUTE_MS, MONTH_RECAP_JOURNAL_DAYS, PERIOD_MIN_PLAYED_MS } from "@/lib/constants";
import { habitOf, type Phrase } from "@/lib/sentences";
import { daysOfMonthSoFar, type MonthStats } from "@/lib/stats";
import { formatDate, formatDayAndMonth, formatMonthAndYear, parseVaultimeDate, type DayPart } from "@/lib/time";
import type { Game, GameStatusChange } from "@/lib/types";
import { amountWords, capitalize, countWords, DAY_PART_WORDS, numberWords, type GameName } from "@/lib/words";
import { finishedBetween, longestSession, type LongestSession } from "@/lib/year-story";

/** The game played most in a month, as the core picks it. */
export interface MonthGame {
  gameId: string;
  /** Its part of the month's active time, as the core splits it. */
  activeMs: number;
  /** Days it was played on. */
  days: number;
  /** The part of the day that holds most of its own time, when there is a clear one. */
  part: DayPart | null;
}

export interface MonthRecap {
  year: number;
  /** January is 0. */
  month: number;
  /** This month, which may still get more play. */
  current: boolean;
  /** Time with a game running, games side by side counted once. */
  playedMs: number;
  activeMs: number;
  daysPlayed: number;
  /** Days of the month so far, all of them for a past month, from the first day with play in the month the history begins in. */
  daysOfMonth: number;
  /** Games played in the month, hidden ones included. */
  gamesCount: number;
  /** The game played most, null when it may not be named or was active under a minute, so no other is said to be it. */
  game: MonthGame | null;
  /** The longest session that started in the month, null when its game may not be named. */
  longest: LongestSession | null;
  /** Games first played in the month that may be named, the earliest first. */
  newGames: { gameId: string; at: Date }[];
  /** Games marked finished in the month that may be named, the earliest first. */
  finished: { gameId: string; at: Date }[];
  /** The first day with play of all, when the history begins in this month. */
  startedOn: Date | null;
}

/** The recap of `stats`' month. Games `named` refuses count in the hours but are never named. */
export function monthRecap({
  stats,
  statusChanges,
  named,
  leads = named,
  now = new Date(),
}: {
  stats: MonthStats;
  statusChanges: GameStatusChange[];
  /** Whether a game may be named: known and not hidden. */
  named: (gameId: string) => boolean;
  /** Whether the game played most may be named, as `named` says unless a page names every game it counts. */
  leads?: (gameId: string) => boolean;
  now?: Date;
}): MonthRecap {
  const { year, month } = stats;
  const first = new Date(year, month, 1);
  const next = new Date(year, month + 1, 1);
  // A game left running while the player was away does not lead, and one
  // played most that may not be named leaves the game out, so no other is
  // said to be it.
  const top = stats.split[0];
  const topNamed = top !== undefined && top.activeMs >= MINUTE_MS && leads(top.gameId);
  let days = 0;
  if (topNamed) {
    for (const play of stats.days.values()) {
      if (play.games.some((game) => game.gameId === top.gameId && game.runtimeMs > 0)) days += 1;
    }
  }
  const startedOn = stats.beganOn;
  return {
    year,
    month,
    current: now >= first && now < next,
    playedMs: stats.playedMs,
    activeMs: stats.activeMs,
    daysPlayed: stats.daysPlayed,
    daysOfMonth: daysOfMonthSoFar(year, month, now, startedOn),
    gamesCount: stats.games.length,
    game: topNamed
      ? {
          gameId: top.gameId,
          activeMs: top.activeMs,
          days,
          part: habitOf(stats.topGameHours),
        }
      : null,
    longest: stats.longest && named(stats.longest.game_id) ? longestSession(stats.longest) : null,
    newGames: stats.newGames.filter((game) => named(game.gameId)),
    finished: finishedBetween(first, next, statusChanges, named),
    startedOn,
  };
}

/**
 * The recap of `stats`' month as a page tells it, which names a game only
 * while it is in the library, by `looks`, and not hidden. Stats names
 * hidden games in its rows and tiles, so there the sentence names the game
 * played most too (`namesHiddenTop`), while the new and finished games
 * leave them out.
 */
export function recapForPage(
  stats: MonthStats,
  {
    looks,
    statusChanges,
    now,
    namesHiddenTop = false,
  }: {
    looks: ReadonlyMap<string, { game: Pick<Game, "is_hidden"> }>;
    statusChanges: GameStatusChange[];
    now: Date;
    namesHiddenTop?: boolean;
  },
): MonthRecap {
  const named = (gameId: string) => looks.get(gameId)?.game.is_hidden === false;
  const inLibrary = (gameId: string) => looks.has(gameId);
  return monthRecap({ stats, statusChanges, named, leads: namesHiddenTop ? inLibrary : named, now });
}

/**
 * The month the journal recaps on `today` ("2026-12-03"), the month before,
 * January as 0, while `today` is among the first days of its month, else
 * null.
 */
export function recapMonthOf(today: string): { year: number; month: number } | null {
  const day = parseVaultimeDate(today);
  if (day.getDate() > MONTH_RECAP_JOURNAL_DAYS) return null;
  const before = new Date(day.getFullYear(), day.getMonth() - 1, 1);
  return { year: before.getFullYear(), month: before.getMonth() };
}

/** "November", or "November 2025" for a month of another year than `now`'s. */
export function monthName(year: number, month: number, now = new Date()): string {
  const date = new Date(year, month, 1);
  return year === now.getFullYear() ? formatDate(date, { month: "long" }) : formatMonthAndYear(date);
}

/**
 * "Thirty-eight hours on nineteen days. *Wild Ante* led with fourteen hours
 * of active play on nine of them, mostly in the evening." The part of the
 * day is the top game's own, left out where no part holds most of its time.
 * A month the history begins in says since when it counts.
 */
export function monthSentence(recap: MonthRecap, titleOf: (gameId: string) => GameName, now = new Date()): Phrase {
  if (recap.playedMs < PERIOD_MIN_PLAYED_MS) {
    return { before: recap.current ? "Nothing played this month yet." : `Nothing played in ${monthName(recap.year, recap.month, now)}.` };
  }
  const since = recap.startedOn ? ` since Vaultime began counting on ${formatDayAndMonth(recap.startedOn)}` : "";
  const amount = `${capitalize(amountWords(recap.playedMs))} on ${countWords(recap.daysPlayed, "day")}${since}`;
  const { game } = recap;
  if (!game) {
    return { before: recap.gamesCount > 1 ? `${amount}, across ${countWords(recap.gamesCount, "game")}.` : `${amount}.` };
  }
  const mostly = game.part ? `, mostly ${DAY_PART_WORDS[game.part].adverb}` : "";
  if (recap.gamesCount === 1) return { before: `${amount}. All of it in `, em: titleOf(game.gameId).within, after: `${mostly}.` };
  // Its days are some of the month's, so they count as "of them".
  const days =
    recap.daysPlayed < 2 ? "" : game.days >= recap.daysPlayed ? " on all of them" : ` on ${numberWords(game.days)} of them`;
  return {
    before: `${amount}. `,
    em: titleOf(game.gameId).start,
    after: ` led with ${amountWords(game.activeMs)} of active play${days}${mostly}.`,
  };
}
