// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The library groups games by where they came from: a launcher, the folder
// scan, by hand, or as a stand-in for a game a backup did not hold. A game
// counts for the launcher of every copy of it.

import { ANDROID_LAUNCHER, STAND_IN_LAUNCHER } from "@/lib/constants";
import { isStandIn } from "@/lib/game-metadata";
import { compareTitles } from "@/lib/game-sort";
import { FOLDER_SCAN, launcherName } from "@/lib/links";
import type { EarlierPlaytime, Game, GameLink } from "@/lib/types";

/** The launcher of games added by hand, which name none. */
export const BY_HAND = "manual";

/** A game's launcher as the library groups it: its launcher source, or `BY_HAND`. */
export function launcherKey(source: string | null): string {
  return source ?? BY_HAND;
}

/** "Steam", "Found in folders", "Added by hand" or "Stand-ins". */
export function launcherTitle(launcher: string): string {
  if (launcher === FOLDER_SCAN) return "Found in folders";
  if (launcher === BY_HAND) return "Added by hand";
  if (launcher === STAND_IN_LAUNCHER) return "Stand-ins";
  return launcherName(launcher) ?? launcher;
}

/** "through Steam", "on Android", "in games found in folders", "in games added by hand" or "in stand-ins", for prose. */
export function launcherWhere(launcher: string): string {
  if (launcher === FOLDER_SCAN) return "in games found in folders";
  if (launcher === BY_HAND) return "in games added by hand";
  if (launcher === STAND_IN_LAUNCHER) return "in stand-ins";
  if (launcher === ANDROID_LAUNCHER) return "on Android";
  return `through ${launcherTitle(launcher)}`;
}

/** How a game picked among a phone's apps is tracked, as it has no program. */
export const COUNTED_ON_ANDROID = "Counted from Android's record of what was in front.";

/** The time a game counts on a launcher: what its copies from there recorded and what the launcher counted before Vaultime. */
export function timeOnLauncher(
  game: { launcherMs: Record<string, number>; earlier: EarlierPlaytime | null },
  launcher: string,
): number {
  return (game.launcherMs[launcher] ?? 0) + (game.earlier?.source === launcher ? game.earlier.earlier_ms : 0);
}

/** What a game's play counts for, as the core splits play by launcher: its launcher, or `STAND_IN_LAUNCHER` for a stand-in. */
export function launcherOfGame(game: Game): string | null {
  return isStandIn(game) ? STAND_IN_LAUNCHER : game.launcher_source;
}

/** The launchers of a game and of the games that count as it, here or on another PC, each once. */
export function launchersOfGame(game: Game, links: GameLink[]): string[] {
  const linked = links
    .filter((link) => link.linked_game_id === game.id)
    .map((link) => (link.stand_in ? STAND_IN_LAUNCHER : link.launcher_source));
  return [...new Set([launcherOfGame(game), ...linked].map(launcherKey))];
}

/** Each launcher with how many games count for it, most first, with the folder scan, games added by hand and stand-ins last. */
export function launcherCounts(games: { launchers: string[] }[]): { launcher: string; count: number }[] {
  const counts = new Map<string, number>();
  for (const game of games) {
    for (const launcher of game.launchers) counts.set(launcher, (counts.get(launcher) ?? 0) + 1);
  }
  const notALauncher = (launcher: string) =>
    Number(launcher === FOLDER_SCAN || launcher === BY_HAND || launcher === STAND_IN_LAUNCHER);
  return [...counts]
    .map(([launcher, count]) => ({ launcher, count }))
    .sort(
      (a, b) =>
        notALauncher(a.launcher) - notALauncher(b.launcher) ||
        b.count - a.count ||
        compareTitles(launcherTitle(a.launcher), launcherTitle(b.launcher)),
    );
}
