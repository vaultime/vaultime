// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Hour marks in a game: ten hours, twenty-five, fifty, a hundred and on. The
// core finds the marks a game passed and its next one, see
// `playtime::milestones`. The pages put them in words.

import { HOUR_MS } from "@/lib/constants";
import type { NextHourMark } from "@/lib/types";
import { numberWords } from "@/lib/words";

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
