// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { DAY_MS, DAYS_PER_WEEK, JOURNAL_RECORD_MIN_SESSIONS } from "@/lib/constants";
import { countsAsPlay, leftRunning } from "@/lib/sessions";
import { shareOf } from "@/lib/shares";
import { compareTimes, parseVaultimeDate, startOfDay, startOfWeek, toDayKey } from "@/lib/time";
import type { DayShare, JournalWeekPlay, PlayRun, Session, SideBySideGroup, StripPart, WeekStatusChange } from "@/lib/types";

/** One day of the journal, as the core worked it out, with the status changes on it. */
export interface JournalDay {
  /** Local midnight at the start of the day. */
  start: Date;
  /** Sessions that started on this day, in the order they started. */
  sessionIds: string[];
  /** Every session's parts on the strip, in the order they began. */
  parts: StripPart[];
  runs: PlayRun[];
  groups: SideBySideGroup[];
  changes: WeekStatusChange[];
  /** Time with a game running, games side by side counted once. */
  playedMs: number;
}

/** The element of a session's entry or its line on a later day, for jumps between them. */
export function entryId(sessionId: string, dayKey: string): string {
  return `journal-${sessionId}-${dayKey}`;
}

/**
 * The entry a jump to `sessionId` on `dayKey` finds in a week of `play`, as
 * `days` lay it out, with the session it marks: its own, or for a copy of
 * phone play folded into the line of another copy that week, that line on
 * the first day it shows, as the copy has no line of its own there.
 */
export function jumpEntry(
  play: JournalWeekPlay,
  days: JournalDay[],
  sessionId: string,
  dayKey: string,
): { id: string; sessionId: string } {
  const line = Object.entries(play.copies).find(([, folded]) => folded.includes(sessionId))?.[0];
  const shown = line && (days.find((day) => day.sessionIds.includes(line)) ?? days.find((day) => hasSession(day, line)));
  if (!line || !shown) return { id: entryId(sessionId, dayKey), sessionId };
  return { id: entryId(line, toDayKey(shown.start)), sessionId: line };
}

/**
 * The sessions with parts on `day` that began on another day and count
 * time on it, see `sharesOf`, by when they began, each with a line that
 * leads back to it.
 */
export function continuedOn(
  day: JournalDay,
  sessionsById: Map<string, Session>,
  sharesOf: (sessionId: string) => DayShare[],
): Session[] {
  const started = new Set(day.sessionIds);
  const dayKey = toDayKey(day.start);
  const ids = new Set(day.parts.map((part) => part.session_id).filter((id) => !started.has(id)));
  return [...ids]
    .flatMap((id) => {
      const session = sessionsById.get(id);
      return session && sharesOf(id).some((share) => share.day === dayKey) ? [session] : [];
    })
    .sort((a, b) => compareTimes(a.started_at_wall, b.started_at_wall));
}

/** Each day's lines in the order they show, continued lines first, by the session whose line it is. */
export function linesOfDays(
  days: JournalDay[],
  sessionsById: Map<string, Session>,
  sharesOf: (sessionId: string) => DayShare[],
): { dayKey: string; sessionIds: string[] }[] {
  return days.map((day) => ({
    dayKey: toDayKey(day.start),
    sessionIds: [...continuedOn(day, sessionsById, sharesOf).map((session) => session.id), ...day.sessionIds],
  }));
}

/** Whether a session has an entry or a part on the day. */
export function hasSession(day: JournalDay, sessionId: string): boolean {
  return day.parts.some((part) => part.session_id === sessionId) || day.sessionIds.includes(sessionId);
}

/** The element of a day, for jumps to it. */
export function dayId(dayKey: string): string {
  return `journal-day-${dayKey}`;
}

/** How many weeks back the week of `day` ("2026-09-28") lies, 0 for this week or no day. */
export function weeksBack(day: string | null): number {
  const [year, month, date] = (day ?? "").split("-").map(Number);
  if (!year || !month || !date) return 0;
  const thisWeek = startOfWeek(new Date());
  const asked = startOfWeek(new Date(year, month - 1, date));
  // Rounded, since a week with a clock change is an hour longer or shorter.
  return Math.min(0, Math.round((asked.getTime() - thisWeek.getTime()) / (DAYS_PER_WEEK * DAY_MS)));
}

/**
 * The finished session that ran longest among those that began in the week
 * and are play, the earlier one on a tie, then the smaller id, as the core
 * picks the longest, so one left running is none. Null for a week with too
 * few to call one longest.
 */
export function longestSession(days: JournalDay[], sessionsById: Map<string, Session>): string | null {
  const finished = days
    .flatMap((day) => day.sessionIds)
    .flatMap((id) => {
      const session = sessionsById.get(id);
      // One still open on another device shows up to its last event and may still grow.
      const settled = session?.ended_at_wall && !session.held_on && !session.still_running_on;
      return settled && countsAsPlay(session) && session.integrity_status !== "suspicious" ? [session] : [];
    });
  const able = finished.filter((session) => !leftRunning(session));
  if (finished.length < JOURNAL_RECORD_MIN_SESSIONS || able.length === 0) return null;
  const before = (session: Session, best: Session) => {
    const start = compareTimes(session.started_at_wall, best.started_at_wall);
    return start < 0 || (start === 0 && session.id < best.id);
  };
  return able.reduce((best, session) =>
    session.counted_runtime_ms > best.counted_runtime_ms ||
    (session.counted_runtime_ms === best.counted_runtime_ms && before(session, best))
      ? session
      : best,
  ).id;
}

/** The Monday of the week `offset` weeks from the one that holds `now`, 0 for that week. */
export function weekStart(offset: number, now: Date): Date {
  return startOfDay(startOfWeek(now), offset * DAYS_PER_WEEK);
}

/**
 * The core's days of the week, with its status changes on their days,
 * newest day first. A day with only changes has no strip.
 */
export function journalDays(week: JournalWeekPlay): JournalDay[] {
  const days = new Map<string, JournalDay>(
    week.days.map((day) => [
      day.day,
      {
        start: parseVaultimeDate(day.day),
        sessionIds: day.session_ids,
        parts: day.parts,
        runs: day.runs,
        groups: day.side_by_side,
        changes: [],
        playedMs: day.played_ms,
      },
    ]),
  );
  for (const change of week.status_changes) {
    const changed = parseVaultimeDate(change.changed_at);
    const key = toDayKey(changed);
    const day = days.get(key) ?? {
      start: startOfDay(changed),
      sessionIds: [],
      parts: [],
      runs: [],
      groups: [],
      changes: [],
      playedMs: 0,
    };
    day.changes.push(change);
    days.set(key, day);
  }
  return [...days.values()].sort((a, b) => b.start.getTime() - a.start.getTime());
}

/**
 * The share of the week's time played that its top game took, its part as
 * the core splits the time between games side by side.
 */
export function leadingShare(play: Pick<JournalWeekPlay, "split" | "played_ms">): number {
  const [top] = play.split;
  return top ? shareOf(top.runtime_ms, play.played_ms) : 0;
}
