// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The games Home offers to pick up where you left off: those set to Playing
// or On hold first, then the others played before, never those called done.

import { parseVaultimeDate } from "@/lib/time";
import type { EarlierPlaytime, GameStatus } from "@/lib/types";

/** What the choice needs of a game, as a game's summary holds it. */
export interface PickUpSource {
  game: { id: string };
  status: GameStatus | null;
  /** When its newest play ended, null for a game Vaultime saw no play of. */
  lastPlayedAt: string | null;
  earlier: Pick<EarlierPlaytime, "last_played_at"> | null;
}

const IN_PROGRESS: ReadonlySet<GameStatus> = new Set(["playing", "on_hold"]);
const DONE: ReadonlySet<GameStatus> = new Set(["finished", "dropped"]);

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
 * called them done.
 */
export function pickUpGames<T extends PickUpSource>(games: T[], featured: string | null): T[] {
  const shown = games.filter((game) => game.game.id !== featured && !(game.status && DONE.has(game.status)));
  const started = shown.filter(inProgress).sort(byLastPlayed);
  const others = shown.filter((game) => !inProgress(game) && game.lastPlayedAt).sort(byLastPlayed);
  return [...started, ...others];
}
