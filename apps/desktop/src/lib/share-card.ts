// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// What the card of a year or a month shows and where it goes. The numbers
// come from the stats page, so the card counts play exactly as the page does.
// Drawing lives in features/stats/share-card-draw.ts.

import { parseOklchList, type Oklch } from "@/lib/color";
import {
  DAYS_PER_WEEK,
  PERIOD_MIN_PLAYED_MS,
  SHARE_CALENDAR_CELL_SHARE,
  SHARE_FORMATS,
  SHARE_TOP_GAMES,
} from "@/lib/constants";
import { markColors, tintForTitle, type ArtColor } from "@/lib/game-tint";
import type { Phrase } from "@/lib/sentences";
import { shareOf, tookPercent } from "@/lib/shares";
import { daysOfMonthSoFar, daysSoFar, heatLevel, monthKey, type MonthStats, type YearStats } from "@/lib/stats";
import type { ThemeMode } from "@/lib/theme";
import { monthName } from "@/lib/month-recap";
import { formatDate, startOfDay, toDayKey, weekdayOf } from "@/lib/time";
import { stableHash } from "@/lib/utils";
import { shareSentence } from "@/lib/year-sentences";

export type ShareFormat = keyof typeof SHARE_FORMATS;
export const SHARE_FORMAT_IDS = Object.keys(SHARE_FORMATS) as ShareFormat[];

/** What the player picked in the share dialog. */
export interface ShareOptions {
  format: ShareFormat;
  /** Game titles and covers on the card. Off, the card names no game. */
  showGames: boolean;
  showCalendar: boolean;
  showPcName: boolean;
  mode: ThemeMode;
}

/** What the card may know about a game. */
export interface ShareGameInfo {
  title: string;
  hidden: boolean;
  cover: string | null;
  /** The main colors of its art, as its tint has them. */
  colors: ArtColor[];
}

export interface ShareGame {
  gameId: string;
  /** Null when titles and covers stay off the card. */
  title: string | null;
  cover: string | null;
  /** Its part of the year's or the month's active time, as the core splits it. */
  activeMs: number;
  /**
   * That part of the active time, from 0 to 1, so the parts of all
   * games add up to the bar and those played side by side never to more.
   */
  share: number;
  /** Its journal mark, one color or two for art with two. */
  marks: Oklch[];
  /** Hue of a typeset cover for a game without art, null for grey art. */
  hue: number | null;
}

export interface ShareCard {
  year: number;
  /** The month of a month's card, January as 0, null for a year's. */
  month: number | null;
  /** The large word of the card: the year, or the month's name, with its year when that is not this one. */
  title: string;
  /** This year or this month, which may still get more play. */
  current: boolean;
  pcName: string | null;
  activeMs: number;
  /** Time with a game running, games side by side counted once, as the stats page's Played. */
  playedMs: number;
  idleMs: number;
  daysPlayed: number;
  /**
   * Days of the year or the month so far, all of them for one that is over,
   * a month counted from the day the history begins on where it lies in it.
   */
  daysOfPeriod: number;
  /** Games played in the year or the month, hidden ones included. */
  gamesCount: number;
  longestStreakDays: number;
  longestSession: { runtimeMs: number; title: string | null } | null;
  /** The month with the most time played, as Stats picks it, January as 0, null on a month's card. */
  busiestMonth: { month: number; playedMs: number } | null;
  /** The games with the largest part of the active time first, as many as the largest format names, never a hidden one. */
  games: ShareGame[];
  /**
   * The part of the active time the game played most took, null when it is
   * hidden or left off, so the card never speaks of it.
   */
  topShare: number | null;
  /**
   * Heat level of every day from the first of the year or the month, -1 for
   * days still to come and for those before the history began.
   */
  days: number[];
  sentence: Phrase;
}

/** The most games any format names. */
const MOST_GAMES = Math.max(...Object.values(SHARE_TOP_GAMES));

/**
 * What a card without titles says under the bar of `games`: the part the
 * game played most took, or with that game hidden or left off, the part
 * of the games in color, so the note never speaks of a game the bar leaves
 * out. A year without active play, or a bar that names no game, has no
 * part to speak of and no note.
 */
export function topGameNote(
  card: Pick<ShareCard, "topShare" | "activeMs" | "gamesCount">,
  games: Pick<ShareGame, "share">[],
): string | null {
  if (card.activeMs <= 0 || (card.topShare === null && games.length === 0)) return null;
  if (card.topShare !== null && card.gamesCount === 1) return "All of your active time was in the one game you played.";
  if (card.topShare !== null) return `The game you played most took ${tookPercent(card.topShare, 1)} % of your active time.`;
  const shown = games.reduce((sum, game) => sum + game.share, 0);
  return `The games in color took ${tookPercent(shown, 1)} % of your active time.`;
}

/** A part of the bar of games on a card without titles: a game's, or with `gameId` null the other games'. */
export interface BarPart {
  gameId: string | null;
  left: number;
  width: number;
}

/**
 * The parts of a bar `width` wide: one for each of `games` by its share,
 * then one for the rest, the games the bar names not, hidden, left off or
 * past its count, so the bar shows the whole split.
 */
export function barParts(games: Pick<ShareGame, "gameId" | "share">[], width: number): BarPart[] {
  const parts: BarPart[] = [];
  let left = 0;
  for (const game of games) {
    parts.push({ gameId: game.gameId, left, width: width * game.share });
    left += width * game.share;
  }
  // Less than half a pixel left draws nothing.
  if (width - left > 0.5) parts.push({ gameId: null, left, width: width - left });
  return parts;
}

/** A game the card may name, for the player to leave off or put back. */
export interface ShareChoice {
  gameId: string;
  title: string;
  cover: string | null;
  activeMs: number;
  /** Left off the card by the player. */
  left: boolean;
}

/**
 * The games a card naming `count` games names, with those left off in their
 * place, so each can be put back. Hidden games never show.
 */
export function shareChoices(
  stats: YearStats | MonthStats,
  gameInfo: (gameId: string) => ShareGameInfo | undefined,
  count: number,
  leftOff: ReadonlySet<string>,
): ShareChoice[] {
  const choices: ShareChoice[] = [];
  let named = 0;
  for (const game of stats.split) {
    if (named >= count) break;
    const info = gameInfo(game.gameId);
    if (!info || info.hidden || game.activeMs <= 0) continue;
    const left = leftOff.has(game.gameId);
    choices.push({ gameId: game.gameId, title: info.title, cover: info.cover, activeMs: game.activeMs, left });
    if (!left) named += 1;
  }
  return choices;
}

/**
 * The card for a year or a month of the stats page, null for one without
 * play. Hidden games count in the totals, as everywhere, but are never named
 * or shown, and the sentence names the game played most only when it is
 * shown.
 */
export function buildShareCard({
  stats,
  gameInfo,
  pcName,
  accentHues,
  options,
  now = new Date(),
}: {
  stats: YearStats | MonthStats;
  gameInfo: (gameId: string) => ShareGameInfo | undefined;
  pcName: string | null;
  accentHues: number[];
  options: Pick<ShareOptions, "showGames" | "showPcName" | "mode">;
  now?: Date;
}): ShareCard | null {
  if (stats.playedMs < PERIOD_MIN_PLAYED_MS) return null;
  const { year } = stats;
  const month = "month" in stats ? stats.month : null;
  const current = year === now.getFullYear() && (month === null || month === now.getMonth());

  // Marks as the stats page gives them, so a game keeps its color.
  const marks = markColors(
    stats.games.map((game) => gameInfo(game.gameId)?.colors ?? tintForTitle("").colors),
    accentHues,
    options.mode,
  );
  const markOf = new Map(stats.games.map((game, index) => [game.gameId, parseOklchList(marks[index].fill)]));

  const byActive = stats.split;
  const shown = (gameId: string) => {
    const info = gameInfo(gameId);
    return info !== undefined && !info.hidden;
  };
  const games: ShareGame[] = byActive
    .filter((game) => game.activeMs > 0 && shown(game.gameId))
    .slice(0, MOST_GAMES)
    .map((game) => {
      const info = gameInfo(game.gameId)!;
      return {
        gameId: game.gameId,
        title: options.showGames ? info.title : null,
        cover: options.showGames ? info.cover : null,
        activeMs: game.activeMs,
        share: shareOf(game.activeMs, stats.activeMs),
        marks: markOf.get(game.gameId) ?? [],
        hue: info.colors[0]?.hue ?? (info.cover ? null : stableHash(info.title) % 360),
      };
    });

  // The game played most, hidden or not, which the card names only when shown.
  const top = byActive[0];
  const topOnCard = top !== undefined && stats.topGame?.hidden !== true && shown(top.gameId);
  const topShare = topOnCard ? shareOf(top.activeMs, stats.activeMs) : null;
  const topShown = topOnCard && options.showGames ? gameInfo(top.gameId)!.title : null;
  const longest = stats.longest;
  const longestTitle =
    longest && options.showGames && shown(longest.game_id) ? gameInfo(longest.game_id)!.title : null;
  // A month has no months to compare.
  const busiest =
    "months" in stats
      ? stats.months.reduce(
          (best, each, index) => {
            const playedMs = each.activeMs + each.idleMs;
            return playedMs > (best?.playedMs ?? 0) ? { month: index, playedMs } : best;
          },
          null as { month: number; playedMs: number } | null,
        )
      : null;
  // A month the history begins in counts its days from that day, as the stats page does.
  const beganOn = "beganOn" in stats ? stats.beganOn : null;
  const began = beganOn ? startOfDay(beganOn) : null;

  return {
    year,
    month,
    title: month === null ? String(year) : monthName(year, month, now),
    current,
    pcName: options.showPcName && pcName?.trim() ? pcName.trim() : null,
    activeMs: stats.activeMs,
    playedMs: stats.playedMs,
    idleMs: stats.idleMs,
    daysPlayed: stats.daysPlayed,
    daysOfPeriod: month === null ? daysSoFar(year, now) : daysOfMonthSoFar(year, month, now, beganOn),
    gamesCount: stats.games.length,
    longestStreakDays: stats.longestStreak?.days ?? 0,
    longestSession: longest ? { runtimeMs: longest.counted_runtime_ms, title: longestTitle } : null,
    busiestMonth: busiest && busiest.playedMs >= PERIOD_MIN_PLAYED_MS ? busiest : null,
    games,
    topShare,
    days: periodDays(year, month).map((day) =>
      day > now || (began !== null && day < began) ? -1 : heatLevel(stats.played.get(toDayKey(day)) ?? 0),
    ),
    sentence: shareSentence({
      year,
      month,
      current,
      topTitle: topShown,
      topShare: topShare ?? 0,
      gamesCount: stats.games.length,
      daysPlayed: stats.daysPlayed,
      weekClock: stats.weekClock,
    }),
  };
}

/** The games a format names. */
export function gamesFor(card: ShareCard, format: ShareFormat): ShareGame[] {
  return card.games.slice(0, SHARE_TOP_GAMES[format]);
}

/** Every day of `year`, or of its `month`, January as 0, the first first, at local midnight. */
function periodDays(year: number, month: number | null): Date[] {
  const days: Date[] = [];
  const within = (day: Date) => day.getFullYear() === year && (month === null || day.getMonth() === month);
  for (let day = new Date(year, month ?? 0, 1); within(day); day = startOfDay(day, 1)) {
    days.push(day);
  }
  return days;
}

/** Where the days of a year or a month sit in a calendar, and how large a day is. */
export interface CalendarGrid {
  columns: number;
  /** Distance from one day to the next, in pixels. */
  pitch: number;
  /** Side of a day's square. */
  cell: number;
  height: number;
  /** Column and row of each day, the first first. */
  places: { column: number; row: number }[];
  /** Where a label stands: a year's column of the week that holds the first of each month, January first, and a month's column of each Monday. */
  labels: { column: number; text: string }[];
}

/** The days of a card across `width` pixels: a year in weeks, Monday on top, a month in one row of days. */
export function cardCalendarGrid(card: Pick<ShareCard, "year" | "month">, width: number): CalendarGrid {
  if (card.month === null) return calendarGrid(card.year, width);
  const days = periodDays(card.year, card.month);
  const pitch = width / days.length;
  const cell = pitch * SHARE_CALENDAR_CELL_SHARE;
  return {
    columns: days.length,
    pitch,
    cell,
    height: cell,
    places: days.map((_, index) => ({ column: index, row: 0 })),
    labels: days.flatMap((day, index) => (weekdayOf(day) === 0 ? [{ column: index, text: String(day.getDate()) }] : [])),
  };
}

/** A year of days in weeks across `width` pixels, Monday on top. */
export function calendarGrid(year: number, width: number): CalendarGrid {
  const lead = weekdayOf(new Date(year, 0, 1));
  const days = periodDays(year, null);
  const places = days.map((_, index) => {
    const slot = index + lead;
    return { column: Math.floor(slot / DAYS_PER_WEEK), row: slot % DAYS_PER_WEEK };
  });
  const columns = places[places.length - 1].column + 1;
  const pitch = width / columns;
  const cell = pitch * SHARE_CALENDAR_CELL_SHARE;
  const labels = days.flatMap((day, index) =>
    day.getDate() === 1 ? [{ column: places[index].column, text: formatDate(day, { month: "short" }) }] : [],
  );
  return { columns, pitch, cell, height: (DAYS_PER_WEEK - 1) * pitch + cell, places, labels };
}

/** A block of a column of the card: its height, and whether it grows into space left over. */
export interface StackBlock {
  height: number;
  /** Most it may grow to. Blocks without one keep their height. */
  maxHeight?: number;
}

/**
 * Tops and heights of blocks stacked from `top` to `bottom` with at least
 * `minGap` between them. Space left over first lets growing blocks grow, up
 * to their largest size. The rest spreads evenly over the gaps, or stays
 * below the blocks, or splits above and below them.
 */
export function stackBlocks(
  blocks: StackBlock[],
  top: number,
  bottom: number,
  minGap: number,
  align: "spread" | "start" | "center" = "spread",
) {
  const gaps = Math.max(blocks.length - 1, 0);
  const fixed = blocks.reduce((sum, block) => sum + block.height, 0) + gaps * minGap;
  let spare = Math.max(0, bottom - top - fixed);
  const heights = blocks.map((block) => {
    const room = Math.max(0, (block.maxHeight ?? block.height) - block.height);
    const grow = Math.min(room, spare);
    spare -= grow;
    return block.height + grow;
  });
  const spread = align === "spread" && gaps > 0;
  const gap = minGap + (spread ? spare / gaps : 0);
  let y = spread || align === "start" ? top : top + spare / 2;
  return heights.map((height) => {
    const placed = { top: y, height };
    y += height + gap;
    return placed;
  });
}

/** How far the preview of a format scales down to fit a box, never up. */
export function previewScale(format: ShareFormat, boxWidth: number, boxHeight: number): number {
  const { width, height } = SHARE_FORMATS[format];
  return Math.max(0, Math.min(1, boxWidth / width, boxHeight / height));
}

/** The file name a card is saved under, "vaultime-2026.png" or for a month "vaultime-2026-11.png". */
export function shareFileName(year: number, month: number | null = null): string {
  return `vaultime-${month === null ? year : monthKey(year, month)}.png`;
}
