// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The sentences of the stats page and the year card.

import {
  HOUR_MS,
  MINUTE_MS,
  SESSION_LONG_MAX_MS,
  SESSION_PLAIN_MAX_MS,
  SESSION_QUICK_MAX_MS,
  SESSION_SHORT_MAX_MS,
  SHARE_QUIET_MAX_DAYS,
  SHARE_QUIET_MONTH_MAX_DAYS,
  WEEKEND_DAYS_PER_WEEK,
  WORKING_DAYS_PER_WEEK,
} from "@/lib/constants";
import type { Phrase } from "@/lib/sentences";
import { mostlyIn } from "@/lib/shares";
import type { SessionShape, Streak } from "@/lib/stats";
import { dayPartOf, formatDate, formatDayRange, type DayPart } from "@/lib/time";
import { stableHash } from "@/lib/utils";
import { amountWords, capitalize, countWords, durationWords, numberWords, type GameName } from "@/lib/words";

/** The part the top game led with, as `rankedPart` gives it: its active part, or its part of the time played where no game was active. */
export interface TopPart {
  partMs: number;
  active: boolean;
}

/** " led with sixty-one hours of active play." */
function ledWith({ partMs, active }: TopPart): string {
  const amount = partMs < MINUTE_MS ? "less than a minute" : amountWords(partMs);
  return ` led with ${amount}${active ? " of active play" : ""}.`;
}

/** "Two hundred twelve hours on ninety days. *Elden Ring* led with sixty-one hours of active play." */
export function yearSentence({
  playedMs,
  daysPlayed,
  topTitle,
  top,
  gamesCount,
  year,
  current,
}: {
  playedMs: number;
  daysPlayed: number;
  topTitle: GameName | null;
  top: TopPart;
  gamesCount: number;
  year: number;
  current: boolean;
}): Phrase {
  if (playedMs < MINUTE_MS || !topTitle) {
    return { before: current ? "Nothing played this year yet." : `Nothing played in ${year}.` };
  }
  const lead = `${capitalize(amountWords(playedMs))} on ${countWords(daysPlayed, "day")}.`;
  if (gamesCount === 1) return { before: `${lead} All of it in `, em: topTitle.within, after: "." };
  return { before: `${lead} `, em: topTitle.start, after: ledWith(top) };
}

/** "Four hundred hours on two hundred ten days since March 2024. *Elden Ring* led with ninety hours of active play." */
export function allTimeSentence({
  playedMs,
  daysPlayed,
  topTitle,
  top,
  gamesCount,
  since,
}: {
  playedMs: number;
  daysPlayed: number;
  topTitle: GameName | null;
  top: TopPart;
  gamesCount: number;
  /** The first day with play. */
  since: Date | null;
}): Phrase {
  if (playedMs < MINUTE_MS || !topTitle || !since) return { before: "Nothing played yet." };
  const lead = `${capitalize(amountWords(playedMs))} on ${countWords(daysPlayed, "day")} since ${formatDate(since, { month: "long", year: "numeric" })}.`;
  if (gamesCount === 1) return { before: `${lead} All of it in `, em: topTitle.within, after: "." };
  return { before: `${lead} `, em: topTitle.start, after: ledWith(top) };
}

/**
 * "Your longest streak was twelve days, 3 to 14 March. Right now you are on
 * four days in a row." `showCurrent` is false for a year or month that is
 * over. The streaks of the span end with it while the current one counts on,
 * so one longer than all of them reaches back before the span and is said
 * alone.
 */
export function streakSentence(
  longest: Streak | null,
  current: number,
  showCurrent: boolean,
  span: "year" | "month" = "year",
): string {
  if (showCurrent && current > 1 && current > (longest?.days ?? 0)) {
    return `Right now you are on ${numberWords(current)} days in a row, reaching back before this ${span}.`;
  }
  const yet = showCurrent ? "yet" : `that ${span}`;
  if (!longest) return `No days played ${yet}.`;
  const now = showCurrent && current > 1 ? ` Right now you are on ${numberWords(current)} days in a row.` : "";
  if (longest.days < 2) return `No two days in a row ${yet}.${now}`;
  return `Your longest streak was ${numberWords(longest.days)} days, ${formatDayRange(longest.start, longest.end)}.${now}`;
}

const PART_PLURALS: Record<DayPart, string> = {
  morning: "mornings",
  afternoon: "afternoons",
  evening: "evenings",
  night: "late nights",
};

/**
 * "Your time to play is *weekend afternoons*." Weekdays and weekends are
 * compared per day, so five working days do not outweigh two free ones.
 * `weekClock` holds time by weekday, Monday first, then by hour.
 */
export function rhythmSentence(weekClock: number[][]): Phrase | null {
  const best = rhythmOf(weekClock);
  return best ? { before: "Your time to play is ", em: best, after: "." } : null;
}

/** "weekend afternoons", the time of the week with the most play per day, null without play. */
function rhythmOf(weekClock: number[][]): string | null {
  const totals = new Map<string, number>();
  weekClock.forEach((hours, weekday) => {
    const weekend = weekday >= WORKING_DAYS_PER_WEEK;
    hours.forEach((ms, hour) => {
      const key = `${weekend ? "weekend" : "weekday"} ${PART_PLURALS[dayPartOf(new Date(2000, 0, 1, hour))]}`;
      totals.set(key, (totals.get(key) ?? 0) + ms / (weekend ? WEEKEND_DAYS_PER_WEEK : WORKING_DAYS_PER_WEEK));
    });
  });
  const [best, ms] = [...totals.entries()].sort((a, b) => b[1] - a[1])[0] ?? ["", 0];
  return ms > 0 ? best : null;
}

/**
 * One line for the card of a year or a month: "Weekend evenings, mostly in
 * *Elden Ring*." or, without game titles, "A year of *weekend evenings*
 * across seven games." One with few days reads as a quiet one. The wording
 * varies between years and months and stays the same for each one.
 */
export function shareSentence({
  year,
  month = null,
  current,
  topTitle,
  topShare,
  gamesCount,
  daysPlayed,
  weekClock,
}: {
  year: number;
  /** The month of a month's card, January as 0, null for a year's. */
  month?: number | null;
  /** This year or month, which may still get more play, so its few days are a span so far and not yet a quiet one. */
  current: boolean;
  /** The game played most, null when titles stay off the card. */
  topTitle: string | null;
  /** Its part of the active time, from 0 to 1. */
  topShare: number;
  gamesCount: number;
  daysPlayed: number;
  weekClock: number[][];
}): Phrase {
  const days = countWords(daysPlayed, "day");
  const games = countWords(gamesCount, "game");
  const rhythm = rhythmOf(weekClock);
  const span = month === null ? "year" : "month";
  const quiet = month === null ? SHARE_QUIET_MAX_DAYS : SHARE_QUIET_MONTH_MAX_DAYS;
  if (daysPlayed < quiet || !rhythm) {
    const opening = current ? `A ${span} so far of ${days}` : `A quiet ${span} of ${days}`;
    if (!topTitle) return { before: `${opening} across ${games}.` };
    if (gamesCount === 1) return { before: `${opening}, all of it in `, em: topTitle, after: "." };
    if (mostlyIn(topShare, 1)) return { before: `${opening}, most of it in `, em: topTitle, after: "." };
    return { before: `${opening} across ${games}, led by `, em: topTitle, after: "." };
  }
  const pick = stableHash(month === null ? String(year) : `${year}-${month}`);
  if (!topTitle) {
    return pick % 2 === 0
      ? { before: `A ${span} of `, em: rhythm, after: ` across ${games}.` }
      : { before: `${capitalize(games)} on ${days}, most often on `, em: rhythm, after: "." };
  }
  if (gamesCount === 1) return { before: `A ${span} of ${rhythm}, all of it in `, em: topTitle, after: "." };
  const led: Phrase[] = [
    { before: "", em: topTitle, after: ` led a ${span} of ${rhythm}.` },
    { before: `A ${span} of ${rhythm} across ${games}, led by `, em: topTitle, after: "." },
  ];
  const wordings: Phrase[] = mostlyIn(topShare, 1)
    ? [{ before: `${capitalize(rhythm)}, mostly in `, em: topTitle, after: "." }, ...led]
    : led;
  return wordings[pick % wordings.length];
}

/** "October was your busiest month, thirty-one hours." */
export function busiestMonthSentence(months: { activeMs: number; idleMs: number }[], year: number): string | null {
  const totals = months.map((month) => month.activeMs + month.idleMs);
  const busiest = totals.indexOf(Math.max(...totals));
  if (busiest < 0 || totals[busiest] < MINUTE_MS) return null;
  const name = formatDate(new Date(year, busiest, 1), { month: "long" });
  return `${name} was your busiest month, ${amountWords(totals[busiest])}.`;
}

/** "2025 was your busiest year, three hundred hours." Null with fewer than two years to compare. */
export function busiestYearSentence(years: { year: number; play: { activeMs: number; idleMs: number } }[]): string | null {
  const played = years.filter(({ play }) => play.activeMs + play.idleMs >= MINUTE_MS);
  if (played.length < 2) return null;
  const busiest = played.reduce((best, each) =>
    each.play.activeMs + each.play.idleMs > best.play.activeMs + best.play.idleMs ? each : best,
  );
  return `${busiest.year} was your busiest year, ${amountWords(busiest.play.activeMs + busiest.play.idleMs)}.`;
}

/** "an hour", "twenty minutes", the length where one sort of session ends. */
function lengthWords(ms: number): string {
  return ms === HOUR_MS ? "an hour" : durationWords(ms);
}

/** "one to two hours", or "twenty minutes to an hour" where the two ends take different units. */
function lengthsWords(fromMs: number, toMs: number): string {
  const inHours = (ms: number) => ms >= HOUR_MS && ms % HOUR_MS === 0;
  if (inHours(fromMs) && inHours(toMs)) return `${numberWords(fromMs / HOUR_MS)} to ${countWords(toMs / HOUR_MS, "hour")}`;
  if (toMs < HOUR_MS) return `${numberWords(fromMs / MINUTE_MS)} to ${countWords(toMs / MINUTE_MS, "minute")}`;
  return `${lengthWords(fromMs)} to ${lengthWords(toMs)}`;
}

const SHAPE_WORDS: Record<SessionShape, string> = {
  quick: `a quick look under ${lengthWords(SESSION_QUICK_MAX_MS)}`,
  short: `a short one under ${lengthWords(SESSION_SHORT_MAX_MS)}`,
  plain: lengthsWords(SESSION_SHORT_MAX_MS, SESSION_PLAIN_MAX_MS),
  long: `a long one of ${lengthsWords(SESSION_PLAIN_MAX_MS, SESSION_LONG_MAX_MS)}`,
  marathon: `a marathon of ${lengthWords(SESSION_LONG_MAX_MS)} or more`,
};

/** "Your most common session was one to two hours." */
export function shapesSentence(shapes: Record<SessionShape, number>): string | null {
  const [shape, count] = (Object.entries(shapes) as [SessionShape, number][]).sort((a, b) => b[1] - a[1])[0];
  return count > 0 ? `Your most common session was ${SHAPE_WORDS[shape]}.` : null;
}
