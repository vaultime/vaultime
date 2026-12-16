// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The games Home offers to pick up where you left off: those set to Playing
// or On hold first, then the others played before, never those called done.

import { PICK_UP_QUIET_DAYS } from "@/lib/constants";
import { isStandIn } from "@/lib/game-metadata";
import { describeSession, partAmount } from "@/lib/session-lines";
import { foldedNotes } from "@/lib/sessions";
import { calendarDaysAgo, formatDate, parseVaultimeDate } from "@/lib/time";
import type { EarlierPlaytime, GameStatus, PlayBefore, Session } from "@/lib/types";

/** What the choice needs of a game, as a game's summary holds it. */
export interface PickUpSource {
  game: { id: string; metadata_json: string };
  status: GameStatus | null;
  /** When its newest play ended, null for a game Vaultime saw no play of. */
  lastPlayedAt: string | null;
  earlier: Pick<EarlierPlaytime, "last_played_at"> | null;
}

const IN_PROGRESS: ReadonlySet<GameStatus> = new Set(["playing", "on_hold"]);
const DONE: ReadonlySet<GameStatus> = new Set(["finished", "dropped"]);

/**
 * Whether Home may offer the game, to pick up or as the game in front:
 * never a stand-in, which holds the play of a game a backup lacked until the
 * player says which game it is.
 */
export function offered(game: PickUpSource): boolean {
  return !isStandIn(game.game);
}

/** Whether the player set the game to Playing or On hold. */
export function inProgress(game: PickUpSource): boolean {
  return game.status !== null && IN_PROGRESS.has(game.status);
}

/**
 * When a game was played last: the later of its last play in Vaultime and
 * the day its launcher last saw it played, where an import of playtime from
 * before Vaultime brought one, as it may have run without Vaultime since.
 */
function playedAt(game: PickUpSource): Date | null {
  const times = [game.lastPlayedAt, game.earlier?.last_played_at].flatMap((at) => (at ? [parseVaultimeDate(at)] : []));
  return times.reduce<Date | null>((last, time) => (last && last >= time ? last : time), null);
}

/** The newer play first, a game never played last. */
function byLastPlayed(a: PickUpSource, b: PickUpSource): number {
  const [first, second] = [playedAt(a), playedAt(b)];
  if (!first || !second) return first ? -1 : second ? 1 : 0;
  return second.getTime() - first.getTime();
}

/**
 * The games to pick up in their order, `featured` left out as the hero
 * shows it: the games set to Playing or On hold by when they were played
 * last, one never played after them, then the other games Vaultime saw
 * play of, newest first. Finished and dropped games stay off, as the player
 * called them done, and so do those Home does not offer.
 */
export function pickUpGames<T extends PickUpSource>(games: T[], featured: string | null): T[] {
  const shown = games.filter(
    (game) => offered(game) && game.game.id !== featured && !(game.status && DONE.has(game.status)),
  );
  const started = shown.filter(inProgress).sort(byLastPlayed);
  const others = shown.filter((game) => !inProgress(game) && game.lastPlayedAt).sort(byLastPlayed);
  return [...started, ...others];
}

/**
 * When a game set to Playing was played last, see `playedAt`, where that
 * lies `PICK_UP_QUIET_DAYS` calendar days or more before `now`, else null. A
 * game On hold says it waits already.
 */
export function quietSince(game: PickUpSource, now: Date): Date | null {
  const last = game.status === "playing" ? playedAt(game) : null;
  return last && calendarDaysAgo(last, now) >= PICK_UP_QUIET_DAYS ? last : null;
}

/** "Not played since Sept", with the year where it is not that of `now`. */
export function quietWords(since: Date, now: Date): string {
  const otherYear = since.getFullYear() !== now.getFullYear();
  return `Not played since ${formatDate(since, { month: "short", year: otherYear ? "numeric" : undefined })}`;
}

/** How a game was left: the newest line the journal shows of its play, and the note on it. */
export interface LeftOff {
  line: Session;
  /** The line's own note, else one on a copy of its play folded into it, which the line shows too. */
  note: string | null;
}

/**
 * How each game was left, by its id, from the journal's `lines` of play,
 * newest first, with the copies folded into each and the player's notes.
 * Only lines that ended count, as an open one reads as playing now, which
 * it may no longer be: its game may have ended a moment before the lines
 * are read again, and one of another device stays open until its end comes.
 */
export function leftOffByGame(
  lines: Session[],
  copiesOf: (sessionId: string) => Session[],
  notes: Record<string, string>,
): Map<string, LeftOff> {
  const left = new Map<string, LeftOff>();
  for (const line of lines) {
    if (!line.ended_at_wall || left.has(line.game_id)) continue;
    const note = notes[line.id] ?? foldedNotes(line, copiesOf(line.id), notes)[0] ?? null;
    left.set(line.game_id, { line, note });
  }
  return left;
}

/**
 * The words under a cover for how its game was left: the note in quotes,
 * else the journal's line of that session without its title and the time
 * it counts, "A return after three weeks, 1h 23m". `before` is what the
 * play of the game held before it, as the core read it with the lines.
 */
export function leftOffWords({ line, note }: LeftOff, before: PlayBefore | undefined): string {
  if (note) return `“${note}”`;
  return `${describeSession(line, { before }).before}, ${partAmount(line.counted_runtime_ms, false)}`;
}
