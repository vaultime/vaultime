// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Play history written as plain sentences. Lines about one session live in
// session-lines.ts, the sentences of the stats page in year-sentences.ts.

import {
  HABIT_MIN_SESSIONS,
  HABIT_MIN_SHARE,
  HOUR_MS,
  MILESTONE_NEAR_PROGRESS,
  MINUTE_MS,
} from "@/lib/constants";
import { markWords, nextProgress } from "@/lib/milestones";
import { CAN, DEVICE } from "@/lib/platform";
import { allOf, mostOfLauncher, mostWentTo } from "@/lib/shares";
import { dayPartOfHour, formatHoursMinutes, formatRelativeDay, type DayPart } from "@/lib/time";
import type { GameStatus, LedgerReport, NextHourMark, SideBySideGroup } from "@/lib/types";
import { stableHash } from "@/lib/utils";
import { amountWords, capitalize, countWords, DAY_PART_WORDS, durationWords, numberWords } from "@/lib/words";

/** A sentence with an optional part set in italics. */
export interface Phrase {
  before: string;
  em?: string;
  after?: string;
}

/**
 * "Twenty-eight hours so far, *ten* of them this past week." Near the next
 * hour mark, as the core found it, it adds how far that is: "A hundred
 * hours is twelve hours away."
 */
export function libraryPlaytime(runtimeMs: number, weekRuntimeMs: number, next?: NextHourMark): Phrase {
  if (runtimeMs < MINUTE_MS) return { before: "The clock has just started." };
  const phrase = playtimeSoFar(runtimeMs, weekRuntimeMs);
  if (!next || nextProgress(next) < MILESTONE_NEAR_PROGRESS || next.left_ms < MINUTE_MS) return phrase;
  const near = ` ${capitalize(markWords(next.hours))} is ${amountWords(next.left_ms)} away.`;
  return phrase.em === undefined ? { before: phrase.before + near } : { ...phrase, after: `${phrase.after ?? ""}${near}` };
}

function playtimeSoFar(runtimeMs: number, weekRuntimeMs: number): Phrase {
  const total = `${capitalize(amountWords(runtimeMs))} so far`;
  if (runtimeMs < HOUR_MS) return { before: `${total}.` };

  const hours = Math.floor(runtimeMs / HOUR_MS);
  const weekHours = Math.floor(weekRuntimeMs / HOUR_MS);
  if (weekHours >= hours) return { before: `${total}, all of them this past week.` };
  if (weekHours === 0) return { before: `${total}.` };
  return { before: `${total}, `, em: numberWords(weekHours), after: " of them this past week." };
}

/**
 * "Thirty-eight hours across twenty-one sessions. You mostly play it *late
 * at night*." `hours` is the game's runtime by hour of the day, as the core
 * places it on the clock. Of a game never played it says how its play
 * comes in where this device counts it, as `countedHere` says.
 */
export function gamePlaytime(
  game: { runtimeMs: number; sessionsCount: number },
  hours: number[],
  countedHere = true,
): Phrase {
  const { runtimeMs, sessionsCount } = game;
  if (sessionsCount === 0) {
    if (!countedHere) return { before: "Not played yet." };
    return {
      before: CAN.trackLive
        ? "Not played yet. Start it however you usually do and the clock starts on its own."
        : `Not played yet. Vaultime counts it from the usage history of this ${DEVICE} once you play it.`,
    };
  }
  const lead =
    sessionsCount === 1
      ? `${capitalize(amountWords(runtimeMs))} in one session.`
      : `${capitalize(amountWords(runtimeMs))} across ${countWords(sessionsCount, "session")}.`;
  const habit = sessionsCount >= HABIT_MIN_SESSIONS ? habitOf(hours) : null;
  if (!habit) return { before: lead };
  return { before: `${lead} You mostly play it `, em: DAY_PART_WORDS[habit].adverb, after: "." };
}

/**
 * What the list of a game's sessions says before it holds one: when they
 * come in where this device counts the game, as `countedHere` says, and
 * nothing more for one that only other devices count.
 */
export function noSessionsYet(countedHere: boolean): string {
  if (!countedHere) return "No sessions yet.";
  return CAN.trackLive
    ? "No sessions yet. They appear here as soon as you play."
    : "No sessions yet. They appear here when you come back to Vaultime after you play.";
}

/** The part of the day that holds most of the playtime, when there is a clear one. */
function habitOf(hours: number[]): DayPart | null {
  const byPart = new Map<DayPart, number>();
  let total = 0;
  hours.forEach((runtimeMs, hour) => {
    const part = dayPartOfHour(hour);
    byPart.set(part, (byPart.get(part) ?? 0) + runtimeMs);
    total += runtimeMs;
  });
  const [part, runtime] = [...byPart.entries()].sort((a, b) => b[1] - a[1])[0] ?? [];
  return part && total > 0 && runtime / total >= HABIT_MIN_SHARE ? part : null;
}

/** "Elden Ring, Hades II and Balatro". */
function listOf(titles: string[]): string {
  return titles.length > 1 ? `${titles.slice(0, -1).join(", ")} and ${titles.at(-1)}` : (titles[0] ?? "");
}

/**
 * "Elden Ring and Hades II ran side by side for 1h 40m." A game that ran
 * through all of it, like a launcher left open, is named first: "Stardew
 * Valley ran alongside Hades II and Balatro for 2h 05m."
 */
export function sideBySideSentence(group: SideBySideGroup, titleOf: (gameId: string) => string): string {
  const time = formatHoursMinutes(group.ms);
  const titles = group.game_ids.map(titleOf);
  if (titles.length <= 2) return `${listOf(titles)} ran side by side for ${time}.`;
  if (group.alongside) {
    const others = group.game_ids.filter((gameId) => gameId !== group.alongside).map(titleOf);
    return `${titleOf(group.alongside)} ran alongside ${listOf(others)} for ${time}.`;
  }
  const atOnce = group.most_at_once > 2 ? `up to ${numberWords(group.most_at_once)}` : "two";
  return `${listOf(titles)} ran side by side, ${atOnce} at a time, for ${time}.`;
}

/** What the ledger of this PC says, in a sentence. */
export function ledgerSentence(ledger: LedgerReport): string {
  if (ledger.broken && ledger.goes_on) {
    return "Its ledger was changed outside Vaultime, so the sessions it covered then are marked Suspicious. It went on under a new key, so play since counts as before.";
  }
  if (ledger.broken) return "Its ledger was changed outside Vaultime, so the sessions it covers are marked Suspicious.";
  if (ledger.missing_sessions > 0) {
    const one = ledger.missing_sessions === 1;
    return `${one ? "One session" : `${ledger.missing_sessions} sessions`} in the ledger ${one ? "is" : "are"} gone from the history without a note that you removed ${one ? "it" : "them"}.`;
  }
  if (ledger.covered_sessions === 0) return "No sessions yet.";
  return ledger.covered_sessions === 1
    ? "It covers your one session, and none is missing."
    : `It covers all ${ledger.covered_sessions} sessions, and none is missing.`;
}

/** "Last played 3 hours ago", "Last played on Monday", "Last played in August". */
export function lastPlayedLine(lastPlayedAt: string | null): string {
  if (!lastPlayedAt) return "Not played yet";
  const when = formatRelativeDay(lastPlayedAt);
  if (when !== "Yesterday" && when.endsWith("day")) return `Last played on ${when}`;
  if (when.startsWith("In ")) return `Last played in ${when.slice("In ".length)}`;
  return `Last played ${when.charAt(0).toLowerCase()}${when.slice(1)}`;
}

/**
 * "Nine sessions, eleven hours and twenty minutes in all. *Saturday* was the
 * longest day." Other weeks read "Eleven hours and twenty minutes over nine
 * sessions" or name the game that took most of the time.
 */
export function weekSentence({
  sessionsCount,
  runtimeMs,
  longestDay,
  daysPlayed,
  topTitle = null,
  topShare = 0,
  gamesCount = 0,
  weekNumber = 0,
  carriedOver = 0,
  current,
}: {
  /** Sessions that began in the week. */
  sessionsCount: number;
  runtimeMs: number;
  longestDay: string | null;
  daysPlayed: number;
  /** The game played most that week, and its part of the time played. */
  topTitle?: string | null;
  topShare?: number;
  gamesCount?: number;
  /** Picks the wording, so weeks read differently. */
  weekNumber?: number;
  /** Sessions that began in another week and counted in this one. */
  carriedOver?: number;
  /** This week, which may still get more play. */
  current: boolean;
}): Phrase {
  if ((sessionsCount === 0 && carriedOver === 0) || !longestDay) {
    return { before: current ? "Nothing played yet this week." : "Nothing played that week." };
  }
  const sessions = countWords(sessionsCount, "session");
  // A session that began in another week, before this one or after it where its clock was set back, counts
  // only its part in this one.
  const parts = carriedOver === 1 ? "part of one" : `parts of ${numberWords(carriedOver)}`;
  const fromBefore = carriedOver > 0 ? ` and ${parts} from another week` : "";
  const onlyCarried = carriedOver === 1 ? "part of a session" : `${parts} sessions`;
  const lead =
    sessionsCount === 0
      ? `${capitalize(durationWords(runtimeMs))} from ${onlyCarried} that began in another week.`
      : weekNumber % 2 === 0
        ? `${capitalize(sessions)}${fromBefore}, ${durationWords(runtimeMs)} in all.`
        : `${capitalize(durationWords(runtimeMs))} ${sessionsCount === 1 ? "in one session" : `over ${sessions}`}${fromBefore}.`;
  if (daysPlayed === 1) return { before: `${lead} All of it on `, em: longestDay, after: "." };
  if (topTitle && gamesCount === 1) return { before: `${lead} All of it in `, em: topTitle, after: "." };
  const leading = topTitle && mostWentTo(topShare, 1);
  if (leading && Math.floor(weekNumber / 2) % 2 === 1) {
    return { before: `${lead} Most of it went to `, em: topTitle, after: "." };
  }
  return { before: `${lead} `, em: longestDay, after: " was the longest day." };
}

/**
 * A launcher's view: "Two hundred twelve hours through Steam, most of it in
 * *Elden Ring*. Steam counted ninety hours before Vaultime." `where` comes
 * from `launcherWhere`, `top` is the game with the most time there and
 * `earlier` what the launcher counted before Vaultime.
 */
export function launcherPlaytime(
  where: string,
  trackedMs: number,
  top: { title: string; ms: number } | null,
  earlier: { launcher: string; ms: number } | null,
): Phrase {
  const counted =
    earlier && earlier.ms >= MINUTE_MS ? ` ${earlier.launcher} counted ${amountWords(earlier.ms)} before Vaultime.` : "";
  if (trackedMs < MINUTE_MS) return { before: `Nothing played ${where} yet.${counted}` };
  const lead = `${capitalize(amountWords(trackedMs))} ${where}`;
  if (!top || !mostOfLauncher(top.ms, trackedMs)) return { before: `${lead}.${counted}` };
  return { before: `${lead}, ${allOf(top.ms, trackedMs) ? "all" : "most"} of it in `, em: top.title, after: `.${counted}` };
}

/**
 * A status change in the journal: "You finished *Hades II* after forty-two
 * hours." `playedMs` is the game's playtime up to the change. The wording of
 * a game put on hold varies from change to change, picked by `changeId`, so
 * each one always reads the same.
 */
export function statusSentence(status: GameStatus, title: string, playedMs: number, changeId: string): Phrase {
  const played = playedMs >= MINUTE_MS ? amountWords(playedMs) : null;
  const after = played ? ` after ${played}` : "";
  switch (status) {
    case "on_hold": {
      const options: Phrase[] = [
        { before: "You put ", em: title, after: ` on hold${after}.` },
        { before: "You set ", em: title, after: played ? ` aside for later, ${played} in.` : " aside for later." },
        { before: "You paused ", em: title, after: played ? `${after}, to pick up again later.` : " for later." },
      ];
      return options[stableHash(changeId) % options.length];
    }
    case "finished":
      return { before: "You finished ", em: title, after: `${after}.` };
    case "dropped":
      return { before: "You put ", em: title, after: ` down${after}.` };
    case "playing":
      return { before: "You picked up ", em: title, after: "." };
    case "backlog":
      return { before: "", em: title, after: " went on your list." };
  }
}
