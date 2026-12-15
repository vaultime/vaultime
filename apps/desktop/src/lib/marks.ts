// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The marks the core finds in a game's history, which of them a line shows
// and their words. The core finds every mark and the day it fell on, see
// `playtime::milestones`. The pages only pick and word them, and call them
// marks, while a game's mark is its color in the journal.

import { JOURNAL_DAY_MARKS_MAX, JOURNAL_LINE_MARKS_MAX } from "@/lib/constants";
import { markWords } from "@/lib/milestones";
import type { Phrase } from "@/lib/sentences";
import type { GameMilestones, Milestone } from "@/lib/types";

/** What a line shows under it: an hour mark the core found, or the week's longest session, which the page picks. */
export type LineMark = { kind: "hours"; hours: number; mark: Milestone } | { kind: "longest_week" };

/** What a seal draws: a mark the core found, or the week's longest session, which the page picks. */
export type SealOf = { kind: "hours"; hours: number } | { kind: "longest_week" };

/** The seal of a line's mark. */
export function sealOf(mark: LineMark): SealOf {
  return mark.kind === "hours" ? { kind: "hours", hours: mark.hours } : mark;
}

/** The order the marks of a line take, which is also the order they keep when room runs short. */
const LINE_ORDER: Record<LineMark["kind"], number> = { hours: 0, longest_week: 1 };

/** Of a line's marks the highest hour mark, as a long first session can pass two, then the week's longest. */
function pickForLine(own: LineMark[]): LineMark[] {
  const highest = own.reduce<LineMark | null>(
    (best, each) => (each.kind === "hours" && (best?.kind !== "hours" || each.hours > best.hours) ? each : best),
    null,
  );
  const rest = own.filter((each) => each.kind !== "hours").slice(0, 1);
  return [...(highest ? [highest] : []), ...rest].sort((a, b) => LINE_ORDER[a.kind] - LINE_ORDER[b.kind]);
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
 * passed after midnight hangs under the next day's line, and the week's
 * longest session `weekLongest` under its own line, on the day it began,
 * `startDay`. A mark of a copy folded into another line hangs under that
 * line, `lineOf`. At most `JOURNAL_LINE_MARKS_MAX` show under a line and
 * `JOURNAL_DAY_MARKS_MAX` on a day: its later lines give way first, and on
 * a line the week's longest before the hours.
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
    if (!mark.session_id || !mark.day || mark.what.kind !== "hours") continue;
    add(lineKey(lineOf(mark.session_id), mark.day), { kind: "hours", hours: mark.what.hours, mark });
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
    if (!mark.session_id || mark.what.kind !== "hours") continue;
    const line = lineOf(mark.session_id);
    bySession.set(line, [...(bySession.get(line) ?? []), { kind: "hours", hours: mark.what.hours, mark }]);
  }
  for (const [id, own] of bySession) bySession.set(id, pickForLine(own).slice(0, JOURNAL_LINE_MARKS_MAX));
  return bySession;
}

/** A line's mark in the journal's voice: "You passed a hundred hours in *Hades*." */
export function lineMarkPhrase(mark: LineMark, title: string): Phrase {
  if (mark.kind === "hours") return { before: `You passed ${markWords(mark.hours)} in `, em: title, after: "." };
  return { before: "The longest session of the week." };
}
