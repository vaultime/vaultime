// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Hour marks in a game: ten hours, twenty-five, fifty, a hundred and on. The
// core finds the marks a game passed and its next one, see
// `playtime::milestones`. The pages put them in words.

import { HOUR_MS, MILESTONE_HOURS, MILESTONE_STEP_HOURS } from "@/lib/constants";
import type { NextHourMark } from "@/lib/types";
import { numberWords } from "@/lib/words";

/** The first hour mark past `hours`. */
export function markAfter(hours: number): number {
  return (
    MILESTONE_HOURS.find((mark) => mark > hours) ??
    (Math.floor(hours / MILESTONE_STEP_HOURS) + 1) * MILESTONE_STEP_HOURS
  );
}

/** The hour marks past `fromMs` up to and including `toMs`, the smallest first. */
export function marksBetween(fromMs: number, toMs: number): number[] {
  const marks: number[] = [];
  for (let mark = markAfter(fromMs / HOUR_MS); mark * HOUR_MS <= toMs; mark = markAfter(mark)) marks.push(mark);
  return marks;
}

/** How far a game has come from the hour mark before its next one to that one, from 0 to 1. */
export function nextProgress(next: NextHourMark): number {
  const span = (next.hours - next.from_hours) * HOUR_MS;
  return span > 0 ? Math.min(1, Math.max(0, 1 - next.left_ms / span)) : 0;
}

/** "ten hours", "a hundred hours", "two thousand hours". */
export function markWords(mark: number): string {
  const THOUSAND = 1000;
  const HUNDRED = 100;
  if (mark % THOUSAND === 0) return `${mark === THOUSAND ? "a" : numberWords(mark / THOUSAND)} thousand hours`;
  return `${mark === HUNDRED ? "a hundred" : numberWords(mark)} hours`;
}
