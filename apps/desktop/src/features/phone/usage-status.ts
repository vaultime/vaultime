// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useSyncExternalStore } from "react";
import { formatDayAndMonth, formatDayRange, startOfDay } from "@/lib/time";
import type { GuessedPlay, UsageRead, WaitingPlay } from "@/lib/types";

/** What the pages know of the phone's reads of its usage history. */
export interface UsageStatus {
  /** Whether Vaultime may read the usage history, null until it asked. */
  access: boolean | null;
  /** Up to when play is counted, in milliseconds since 1970, null before the first read counted any. */
  countedUntilMs: number | null;
  /** Play the last read held open, as it may still go on. */
  waiting: WaitingPlay[];
  /** Where play lies whose times a read could only guess, until the player hides the line about it. */
  clockGuess: NonNullable<UsageRead["clock_guess"]> | null;
}

/**
 * "on 3 December and from 20 to 25 December", the days of the play whose
 * times a read could only guess, plays on the same or touching days as one.
 */
export function guessedDays(plays: GuessedPlay[]): string {
  const days: [Date, Date][] = [];
  for (const play of [...plays].sort((a, b) => a.from_ms - b.from_ms)) {
    const [from, until] = [startOfDay(new Date(play.from_ms)), startOfDay(new Date(play.until_ms))];
    const last = days.at(-1);
    if (last && from.getTime() <= startOfDay(last[1], 1).getTime()) {
      if (until > last[1]) last[1] = until;
    } else {
      days.push([from, until]);
    }
  }
  const named = days.map(([from, until]) =>
    from.getTime() === until.getTime() ? `on ${formatDayAndMonth(from)}` : `from ${formatDayRange(from, until)}`,
  );
  return named.length > 1 ? `${named.slice(0, -1).join(", ")} and ${named.at(-1)}` : (named[0] ?? "");
}

let status: UsageStatus = { access: null, countedUntilMs: null, waiting: [], clockGuess: null };
const listeners = new Set<() => void>();

/** Notes what a check or a read found, for every page that shows it. */
export function noteUsage(next: Partial<UsageStatus>) {
  status = { ...status, ...next };
  for (const listener of listeners) listener();
}

function subscribe(onChange: () => void) {
  listeners.add(onChange);
  return () => listeners.delete(onChange);
}

/** The status of the reads, which follows each new one. */
export function useUsageStatus(): UsageStatus {
  return useSyncExternalStore(
    subscribe,
    () => status,
    () => status,
  );
}
