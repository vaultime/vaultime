// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The marks the core finds in a game's history, which of them a line shows
// and their words. The core finds every mark and the day it fell on, see
// `playtime::milestones`. The pages only pick and word them, and call them
// marks, while a game's mark is its color in the journal.

import { JOURNAL_DAY_MARKS_MAX, JOURNAL_LINE_MARKS_MAX } from "@/lib/constants";
import { markWords } from "@/lib/milestones";
import type { Phrase } from "@/lib/sentences";
import { awayWords } from "@/lib/session-lines";
import { formatCalendarDay, formatHoursMinutes, formatHoursShort, parseVaultimeDate } from "@/lib/time";
import type { GameMilestones, Milestone } from "@/lib/types";

/**
 * What a line shows under it: an hour mark or a record the core found, or
 * the week's longest session, which the page picks. A year's record that is
 * the game's record too says both, `alsoGame`.
 */
export type LineMark =
  | { kind: "hours"; hours: number; mark: Milestone }
  | { kind: "longest_year"; mark: Milestone; alsoGame: boolean }
  | { kind: "longest_game"; mark: Milestone }
  | { kind: "longest_week" };

/**
 * What a seal draws: the hours of an hour mark, the kind of another mark,
 * or the next hour mark with how far of the way there is done, from 0 to 1.
 */
export type SealOf =
  | { kind: "hours"; hours: number }
  | { kind: "first" | "longest_year" | "longest_game" | "longest_week" | "back" | "finished" }
  | { kind: "next"; hours: number; progress: number };

/** The seal of a line's mark. */
export function sealOf(mark: LineMark): SealOf {
  return mark.kind === "hours" ? { kind: "hours", hours: mark.hours } : { kind: mark.kind };
}

/** The seal of a mark of the core. */
export function sealOfMilestone(mark: Milestone): SealOf {
  return mark.what.kind === "hours" ? { kind: "hours", hours: mark.what.hours } : { kind: mark.what.kind };
}

/** A mark of the core as a line shows it, null for one the line says itself or no line shows. */
function lineMarkOf(mark: Milestone): LineMark | null {
  if (mark.what.kind === "hours") return { kind: "hours", hours: mark.what.hours, mark };
  if (mark.what.kind === "longest_year") return { kind: "longest_year", mark, alsoGame: false };
  if (mark.what.kind === "longest_game") return { kind: "longest_game", mark };
  return null;
}

/** The order the marks of a line take, which is also the order they keep when room runs short. */
const LINE_ORDER: Record<LineMark["kind"], number> = { hours: 0, longest_year: 1, longest_game: 2, longest_week: 3 };

/**
 * Of a line's marks the highest hour mark, as a long first session can pass
 * two, and one record: the year's, else the game's, else the week's, the
 * year's with the game's in one.
 */
function pickForLine(own: LineMark[]): LineMark[] {
  const highest = own.reduce<LineMark | null>(
    (best, each) => (each.kind === "hours" && (best?.kind !== "hours" || each.hours > best.hours) ? each : best),
    null,
  );
  const records = own.filter((each) => each.kind !== "hours").sort((a, b) => LINE_ORDER[a.kind] - LINE_ORDER[b.kind]);
  const [first] = records;
  const record =
    first?.kind === "longest_year" ? { ...first, alsoGame: records.some((each) => each.kind === "longest_game") } : first;
  return [highest, record].filter((each): each is LineMark => Boolean(each));
}

/** Where a line's marks are kept: its session and the day it shows on. */
export function lineKey(sessionId: string, dayKey: string): string {
  return `${sessionId}|${dayKey}`;
}

/** The lines of one day of the journal, in the order they show, each by the session whose line it is. */
export interface DayLines {
  dayKey: string;
  sessionIds: string[];
}

/**
 * The marks each line of a week shows, by `lineKey`. A line shows the hour
 * marks its session passed on its day, the highest of them, as a mark
 * passed after midnight hangs under the next day's line, and one record,
 * on the day its session began: the year's or the game's, or the week's
 * longest session `weekLongest`, on the day `startDay` gives. A first
 * session and a return the line says itself. A mark of a copy folded into
 * another line hangs under that line, `lineOf`. At most
 * `JOURNAL_LINE_MARKS_MAX` show under a line and `JOURNAL_DAY_MARKS_MAX` on
 * a day: its later lines give way first, and on a line the record before
 * the hours.
 */
export function lineMarks(
  marks: Milestone[],
  days: DayLines[],
  {
    weekLongest = null,
    startDay = () => null,
    lineOf = (sessionId) => sessionId,
  }: {
    weekLongest?: string | null;
    startDay?: (sessionId: string) => string | null;
    lineOf?: (sessionId: string) => string;
  } = {},
): Map<string, LineMark[]> {
  const found = new Map<string, LineMark[]>();
  const add = (key: string, mark: LineMark) => found.set(key, [...(found.get(key) ?? []), mark]);
  for (const mark of marks) {
    const shown = lineMarkOf(mark);
    if (mark.session_id && mark.day && shown) add(lineKey(lineOf(mark.session_id), mark.day), shown);
  }
  if (weekLongest) {
    const day = startDay(weekLongest);
    if (day) add(lineKey(weekLongest, day), { kind: "longest_week" });
  }
  const shown = new Map<string, LineMark[]>();
  for (const { dayKey, sessionIds } of days) {
    let room = JOURNAL_DAY_MARKS_MAX;
    for (const sessionId of sessionIds) {
      const key = lineKey(sessionId, dayKey);
      const kept = pickForLine(found.get(key) ?? []).slice(0, Math.min(JOURNAL_LINE_MARKS_MAX, room));
      room -= kept.length;
      if (kept.length > 0) shown.set(key, kept);
    }
  }
  return shown;
}

/**
 * The marks under each line of a game's page, by session, as a journal line
 * shows them, all its days at once. A mark of a copy folded into another
 * line hangs under that line, `lineOf`.
 */
export function marksBySession(
  marks: GameMilestones | undefined,
  lineOf: (sessionId: string) => string = (sessionId) => sessionId,
): Map<string, LineMark[]> {
  const bySession = new Map<string, LineMark[]>();
  for (const mark of marks?.reached ?? []) {
    const shown = lineMarkOf(mark);
    if (!mark.session_id || !shown) continue;
    const line = lineOf(mark.session_id);
    bySession.set(line, [...(bySession.get(line) ?? []), shown]);
  }
  for (const [id, own] of bySession) bySession.set(id, pickForLine(own).slice(0, JOURNAL_LINE_MARKS_MAX));
  return bySession;
}

/**
 * The marks a game page lines up, oldest first: all but the year's records,
 * which belong to the journal, and of the game's records only the one that
 * stands.
 */
export function shelfMarks(marks: GameMilestones | undefined): Milestone[] {
  const reached = (marks?.reached ?? []).filter((mark) => mark.what.kind !== "longest_year");
  const standing = reached.filter((mark) => mark.what.kind === "longest_game").at(-1);
  return reached.filter((mark) => mark.what.kind !== "longest_game" || mark === standing);
}

/** The words under a mark on a game page: what it is, and when, "Back after two months" and "3 Jul". */
export function shelfWords(mark: Milestone, now = new Date()): { title: string; detail: string } {
  const when = mark.day ? formatCalendarDay(mark.day, now) : "Before Vaultime";
  const what = mark.what;
  switch (what.kind) {
    case "first":
      return { title: "First played", detail: when };
    case "hours":
      return { title: `${what.hours.toLocaleString("en")} hours`, detail: when };
    case "longest_game":
    case "longest_year":
      return { title: "Longest session", detail: `${formatHoursMinutes(what.runtime_ms)}, ${when}` };
    case "back": {
      const away = mark.day ? awayWords(parseVaultimeDate(what.away_since), parseVaultimeDate(mark.day)) : "a break";
      return { title: `Back after ${away}`, detail: when };
    }
    case "finished":
      return { title: "Finished", detail: `${formatHoursShort(what.played_ms)}, ${when}` };
  }
}

/** A line's mark in the journal's voice: "You passed a hundred hours in *Hades*." */
export function lineMarkPhrase(mark: LineMark, title: string): Phrase {
  switch (mark.kind) {
    case "hours":
      return { before: `You passed ${markWords(mark.hours)} in `, em: title, after: "." };
    case "longest_year":
      return mark.alsoGame
        ? { before: "Your longest session yet, of the year and of ", em: title, after: "." }
        : { before: "Your longest session of the year yet." };
    case "longest_game":
      return { before: "Your longest session yet in ", em: title, after: "." };
    case "longest_week":
      return { before: "The longest session of the week." };
  }
}
