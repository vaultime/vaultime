// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The numbers of the stats page, from the core's year or month of play.

import {
  DAYS_PER_WEEK,
  HEATMAP_STEPS_MS,
  HOURS_PER_DAY,
  MONTHS_PER_YEAR,
  SESSION_LONG_MAX_MS,
  SESSION_PLAIN_MAX_MS,
  SESSION_QUICK_MAX_MS,
  SESSION_SHORT_MAX_MS,
} from "@/lib/constants";
import { groupByBucket, type BucketPlay, type GamePlay } from "@/lib/play-totals";
import { calendarDaysAgo, parseVaultimeDate, startOfDay } from "@/lib/time";
import type { MonthPlay, PeriodPlay, PlayTotal, Session, YearPlay } from "@/lib/types";

/** Session lengths from a quick look to a marathon, shortest first, as the core sorts them. */
export const SESSION_SHAPES = ["quick", "short", "plain", "long", "marathon"] as const;
export type SessionShape = (typeof SESSION_SHAPES)[number];

export interface GameYear extends GamePlay {
  /** Sessions that started in the year. */
  sessionsCount: number;
  /** The most one of them counts. */
  longestSessionMs: number;
}

export interface Streak {
  days: number;
  start: Date;
  end: Date;
}

/**
 * What the stats page shows for a year or for all time. The core counts
 * every time played with games side by side once, and each game's time
 * apart.
 */
export interface PlayStats {
  /** Time with a game running, games side by side counted once. */
  playedMs: number;
  /** Of that, the time some game was played actively. */
  activeMs: number;
  /** And the time the games only ran idle. */
  idleMs: number;
  sessionsCount: number;
  /**
   * What was played on each local day with play, by `toDayKey`: its time
   * played, active and idle, and each game's time. Time counts on the day
   * it happened.
   */
  days: Map<string, BucketPlay>;
  /** Time with a game running on each local day, games side by side counted once, as the journal counts its days. */
  played: Map<string, number>;
  daysPlayed: number;
  longestStreak: Streak | null;
  /** Days in a row with play up to today, or up to yesterday while today has none yet. */
  currentStreak: number;
  /** Active time by weekday, Monday first, then by hour of the day, games side by side counted once. */
  weekClock: number[][];
  /** Each game's own time, most runtime first. */
  games: GameYear[];
  /** Each game's part of the time played, which adds up to it, the game played most first. */
  split: GamePlay[];
  /** The game played most, the first of `split`, hidden or not. */
  topGame: { gameId: string; hidden: boolean } | null;
  shapes: Record<SessionShape, number>;
  longest: Session | null;
}

export interface YearStats extends PlayStats {
  year: number;
  /** What was played in each month, January first, its time as `days` counts it. */
  months: BucketPlay[];
}

export interface MonthStats extends PlayStats {
  year: number;
  /** January is 0. */
  month: number;
  /** Games first played in the month, by the game each counts as, the earliest first. */
  newGames: { gameId: string; at: Date }[];
  /** The first day with play of all, of any device, when the history begins in this month, else null. */
  beganOn: Date | null;
  /** The runtime of the game played most by hour of the day, midnight first, empty without one. */
  topGameHours: number[];
}

export interface AllTimeStats extends PlayStats {
  /** The first day with play, null without any. */
  firstDay: Date | null;
  /** What was played in each year from the first one with play up to this one, oldest first. */
  years: { year: number; play: BucketPlay }[];
}

const NO_PLAY: BucketPlay = { runtimeMs: 0, activeMs: 0, idleMs: 0, games: [] };

/** How long one session reads, for its line in the journal. The stats page gets its counts from the core. */
export function shapeOf(session: Session): SessionShape {
  const ms = session.counted_runtime_ms;
  if (ms < SESSION_QUICK_MAX_MS) return "quick";
  if (ms < SESSION_SHORT_MAX_MS) return "short";
  if (ms < SESSION_PLAIN_MAX_MS) return "plain";
  if (ms < SESSION_LONG_MAX_MS) return "long";
  return "marathon";
}

/** How bright a day of the year calendar is for its time played, 0 for none up to one past the last step. */
export function heatLevel(playedMs: number): number {
  if (playedMs <= 0) return 0;
  return 1 + HEATMAP_STEPS_MS.filter((step) => playedMs >= step).length;
}

/** Each period with play, its time as the core counts it and each game's time in it from `games`. */
function periodsOf(periods: PeriodPlay[], games: PlayTotal[]): Map<string, BucketPlay> {
  const gamesOf = groupByBucket(games);
  return new Map(
    periods.map((period) => [
      period.bucket,
      {
        runtimeMs: period.played_ms,
        activeMs: period.active_ms,
        idleMs: period.idle_ms,
        games: gamesOf.get(period.bucket)?.games ?? [],
      },
    ]),
  );
}

/**
 * Everything the stats page shows for `year`, from the core's year of play.
 * Time and streaks count on the day they happened, sessions in the year they
 * started.
 */
export function yearStats(year: number, play: YearPlay): YearStats {
  const monthsByKey = periodsOf(play.periods, play.period_games);
  const months = Array.from({ length: MONTHS_PER_YEAR }, (_, index) => {
    const key = `${year}-${String(index + 1).padStart(2, "0")}`;
    return monthsByKey.get(key) ?? NO_PLAY;
  });
  return { ...playStats(play), year, months };
}

/** Everything the stats page shows for `month` of `year`, January as 0, from the core's month of play. */
export function monthStats(year: number, month: number, play: MonthPlay): MonthStats {
  return {
    ...playStats(play.play),
    year,
    month,
    newGames: play.new_games.map((game) => ({ gameId: game.game_id, at: parseVaultimeDate(game.at) })),
    beganOn: play.began_on ? parseVaultimeDate(play.began_on) : null,
    topGameHours: play.top_game_hours,
  };
}

/** "2026-11", how settings and addresses name a month, January as 0. */
export function monthKey(year: number, month: number): string {
  const first = new Date(year, month, 1);
  return `${first.getFullYear()}-${String(first.getMonth() + 1).padStart(2, "0")}`;
}

/**
 * The year and month, January as 0, of a key like "2026-11", null for
 * anything else. The year takes four digits and no leading zero, as a date
 * reads a year under 100 as one of the 1900s.
 */
export function parseMonthKey(key: string | null | undefined): { year: number; month: number } | null {
  const match = key?.match(/^([1-9]\d{3})-(\d{2})$/);
  if (!match) return null;
  const month = Number(match[2]) - 1;
  return month >= 0 && month < MONTHS_PER_YEAR ? { year: Number(match[1]), month } : null;
}

/**
 * Days of `month` of `year` up to and including today, all of them for a
 * past month and none for one to come, counted from `from` where it lies in
 * the month, as the day the history begins on.
 */
export function daysOfMonthSoFar(year: number, month: number, now = new Date(), from: Date | null = null): number {
  const first = new Date(year, month, 1);
  const next = new Date(year, month + 1, 1);
  const start = from && from > first && from < next ? startOfDay(from) : first;
  const end = next <= now ? next : startOfDay(now, 1);
  return Math.max(0, calendarDaysAgo(start, end));
}

/** Everything the stats page shows for all time, from the core's play of every day up to `now`. */
export function allTimeStats(play: YearPlay, now = new Date()): AllTimeStats {
  const keys = play.played_days.map((day) => day.bucket).sort();
  const firstDay = keys.length > 0 ? parseVaultimeDate(keys[0]) : null;
  const byYear = periodsOf(play.periods, play.period_games);
  const firstYear = firstDay?.getFullYear() ?? now.getFullYear();
  const years = Array.from({ length: now.getFullYear() - firstYear + 1 }, (_, index) => {
    const year = firstYear + index;
    return { year, play: byYear.get(String(year)) ?? NO_PLAY };
  });
  return { ...playStats(play), firstDay, years };
}

function playStats(play: YearPlay): PlayStats {
  const days = periodsOf(play.played_days, play.days);
  const weekClock = Array.from({ length: DAYS_PER_WEEK }, () => Array<number>(HOURS_PER_DAY).fill(0));
  for (const hour of play.week) {
    const [weekday, clock] = hour.bucket.split("-").map(Number);
    if (weekClock[weekday]?.[clock] !== undefined) weekClock[weekday][clock] = hour.active_ms;
  }

  const shapes = Object.fromEntries(
    SESSION_SHAPES.map((shape, index) => [shape, play.session_lengths[index] ?? 0]),
  ) as Record<SessionShape, number>;
  const games = play.games.map((game) => ({
    gameId: game.game_id,
    runtimeMs: game.runtime_ms,
    activeMs: game.active_ms,
    idleMs: game.idle_ms,
    sessionsCount: play.sessions_by_game[game.game_id] ?? 0,
    longestSessionMs: play.longest_by_game[game.game_id] ?? 0,
  }));
  const streak = play.longest_streak;

  return {
    playedMs: play.played_ms,
    activeMs: play.active_ms,
    idleMs: play.idle_ms,
    sessionsCount: play.sessions_count,
    days,
    played: new Map(play.played_days.map((day) => [day.bucket, day.played_ms])),
    daysPlayed: play.days_played,
    longestStreak: streak
      ? { days: streak.days, start: parseVaultimeDate(streak.start), end: parseVaultimeDate(streak.end) }
      : null,
    currentStreak: play.current_streak,
    weekClock,
    games,
    split: play.split.map((game) => ({
      gameId: game.game_id,
      runtimeMs: game.runtime_ms,
      activeMs: game.active_ms,
      idleMs: game.idle_ms,
    })),
    topGame: play.top_game ? { gameId: play.top_game.game_id, hidden: play.top_game.hidden } : null,
    shapes,
    // Read with the year, so its time is the one it was picked by.
    longest: play.longest_session,
  };
}

/** Days of the year up to and including today, or all of them for a past year. */
export function daysSoFar(year: number, now = new Date()): number {
  const end = year < now.getFullYear() ? new Date(year + 1, 0, 1) : startOfDay(now, 1);
  return Math.max(0, calendarDaysAgo(new Date(year, 0, 1), end));
}
