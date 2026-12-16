// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Switches the core keeps in a game's metadata.

import type { Game } from "@/lib/types";

/** Whether a switch in a game's metadata is on, off when it is missing or the metadata does not read. */
function metadataFlag(game: Pick<Game, "metadata_json">, flag: "steps_aside" | "favorite" | "stand_in"): boolean {
  try {
    const metadata: unknown = JSON.parse(game.metadata_json || "{}");
    return typeof metadata === "object" && metadata !== null && flag in metadata && (metadata as Record<string, unknown>)[flag] === true;
  } catch {
    return false;
  }
}

/** Whether a game counts only while no other game runs, like a launcher or a game's client. The core sets its time beside other games aside. */
export function stepsAside(game: Game): boolean {
  return metadataFlag(game, "steps_aside");
}

/** Whether a game is one of the player's favorites. */
export function isFavorite(game: Game): boolean {
  return metadataFlag(game, "favorite");
}

/** Whether a game stands in for one a backup did not hold, which the core made so the play recorded for it keeps counting. */
export function isStandIn(game: Pick<Game, "metadata_json">): boolean {
  return metadataFlag(game, "stand_in");
}

/** What a stand-in game is and what to do with it. */
export const STAND_IN_HINT =
  "A backup held play of this game without its record, so Vaultime keeps that play under a stand-in. Pick the game it is under Counts as, or remove it.";
