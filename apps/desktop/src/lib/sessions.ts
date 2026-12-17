// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { SESSION_LEFT_RUNNING_MIN_MS, SESSION_LEFT_RUNNING_MIN_PERCENT } from "@/lib/constants";
import { compareTimes } from "@/lib/time";
import type { OwnCopy, Session } from "@/lib/types";
import { plural } from "@/lib/words";

/** Copies of a phone's play that count nothing, as the core folds them for the lists of every session. */
export interface FoldedCopies {
  /** By the session whose line they fold into. */
  lines: Record<string, string[]>;
  /** Those no line shows: no copy that counts holds their time, and none a correction pairs them with has a line. */
  unshown: ReadonlySet<string>;
  /** By line, the copy of this device a correction from the line corrects. */
  own: Record<string, OwnCopy>;
  /** Of a line and the copies folded into it, each a correction wrote of another of them, with the session it corrects. */
  corrects: Record<string, string>;
}

/** No copies folded, as before the first load. */
export const NOTHING_FOLDED: FoldedCopies = { lines: {}, unshown: new Set(), own: {}, corrects: {} };

/** The line each copy folds into, by the copy's id, from `lines`, the copies by the line they fold into. */
export function lineOfCopies(lines: Record<string, string[]>): Map<string, string> {
  return new Map(Object.entries(lines).flatMap(([line, copies]) => copies.map((copy) => [copy, line] as const)));
}

/**
 * The lines of a list of every session that `keep` takes, newest first: a
 * copy of a phone's play that counts nothing has none of its own, the
 * line of the copy that holds its time names it, as in the journal.
 */
export function sessionLines(
  sessions: Session[],
  folded: FoldedCopies,
  keep: (session: Session) => boolean,
): {
  lines: Session[];
  copiesOf: (sessionId: string) => Session[];
  ownCopyOf: (sessionId: string) => OwnCopy | undefined;
} {
  const byId = new Map(sessions.map((session) => [session.id, session]));
  const inLines = new Set([...Object.values(folded.lines).flat(), ...folded.unshown]);
  return {
    lines: sessions
      .filter((session) => keep(session) && !inLines.has(session.id))
      .sort((a, b) => compareTimes(b.started_at_wall, a.started_at_wall)),
    copiesOf: (sessionId) =>
      (folded.lines[sessionId] ?? []).flatMap((id) => {
        const copy = byId.get(id);
        return copy ? [copy] : [];
      }),
    ownCopyOf: (sessionId) => folded.own[sessionId],
  };
}

/**
 * The notes on `copies`, folded into `line`, which that line shows, as a
 * copy that counts nothing has no line of its own. Each text once. Copies
 * fold by the phone's app, which may stand for two games, so a line shows
 * only the notes of copies of its game as shown, which a game linked to it
 * shows as.
 */
export function foldedNotes(line: Session, copies: Session[], notes: Record<string, string>): string[] {
  const own = copies.filter((copy) => copy.game_id === line.game_id && notes[copy.id]);
  return [...new Set(own.map((copy) => notes[copy.id]))];
}

/**
 * Whether a session is play, as the core tells it in `counts_as_play`: one
 * that adds time to the totals, or an open one none of whose time counts
 * with another copy, as one that just started. A copy whose time all
 * counts in another copy is none, nor is a finished session whose time was
 * all taken out. It stays in the history as no play.
 */
export function countsAsPlay(session: Session): boolean {
  return session.counts_as_play;
}

/**
 * Whether a game was left running while nobody played, as overnight: most of
 * the time that counts was idle. Such a session is never the longest. Same
 * as `left_running` in the core.
 */
export function leftRunning(session: Session): boolean {
  const counted = session.counted_runtime_ms;
  return counted >= SESSION_LEFT_RUNNING_MIN_MS && session.counted_idle_ms * 100 >= counted * SESSION_LEFT_RUNNING_MIN_PERCENT;
}

/** What the button that shows every one of `lines` says, which counts those that are play, as Totals does. */
export function showAllLines(lines: Session[]): string {
  const play = lines.filter(countsAsPlay).length;
  return play > 0 ? `Show all ${plural(play, "session")}` : "Show all";
}
