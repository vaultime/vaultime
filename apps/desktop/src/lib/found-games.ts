// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { DiscoveredGame, NewGames } from "@/lib/types";

/**
 * Programs and install folders of the games a discovery list shows, which the look for new games then offers no more
 * and adds only once one runs. A scan's find names only its program, as its folder is only where the program lies and
 * may hold other games, as the core's rule of one install reads it.
 */
export function offeredPaths(games: DiscoveredGame[]): string[] {
  return games
    .filter((game) => !game.already_added)
    .flatMap((game) =>
      game.install_folder && game.source !== "folder_scan"
        ? [game.executable_path, game.install_folder]
        : [game.executable_path],
    );
}

/** Whether a dialog that comes from the address, or the palette, is open, so found games wait. */
export function otherDialogOpen(search: URLSearchParams, paletteOpen: boolean): boolean {
  return (
    paletteOpen ||
    search.get("discover") === "1" ||
    search.get("add") === "1" ||
    search.get("share") === "1" ||
    search.get("shortcuts") === "1" ||
    search.has("do")
  );
}

/** Heading and sentence of the discover dialog when it offers the games a look found. */
export function foundGamesText(found: NewGames): { title: string; description: string } {
  const many = found.games.length !== 1;
  return {
    title: many ? "New games found" : "A new game found",
    description: `Vaultime looked through your launchers. ${many ? "These are" : "This is"} installed but not in your library yet.`,
  };
}

/** The sentence of the dialog about the games a look added. */
export function addedGamesText(count: number): string {
  return count === 1
    ? "Vaultime found this game in your launchers and added it, so its play counts from when it was added. Keep it, or remove it if you do not want it."
    : "Vaultime found these games in your launchers and added them, so their play counts from when they were added. Keep them, or remove the ones you do not want.";
}
