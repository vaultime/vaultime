// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useMemo } from "react";
import { useLibrary } from "@/features/library/library-context";
import { useUsageStatus } from "./usage-status";

/** Play of one game the last read held open, as the library shows the game. */
export interface HeldBackPlay {
  /** The game the library shows, which a phone game linked to another device's game counts as. */
  gameId: string;
  /** When the game last left the front. */
  untilMs: number;
  /** How long it was in front. */
  inFrontMs: number;
}

/**
 * The play a phone's last read holds open, as coming back to a game within
 * the gap continues its session, latest first and one entry per game.
 */
export function useHeldBack(): HeldBackPlay[] {
  const { links } = useLibrary();
  const { waiting } = useUsageStatus();
  return useMemo(() => {
    const byGame = new Map<string, HeldBackPlay>();
    for (const play of waiting) {
      const gameId = links.find((link) => link.game_id === play.game_id)?.linked_game_id ?? play.game_id;
      const known = byGame.get(gameId);
      byGame.set(gameId, {
        gameId,
        untilMs: Math.max(known?.untilMs ?? play.until_ms, play.until_ms),
        inFrontMs: (known?.inFrontMs ?? 0) + play.in_front_ms,
      });
    }
    return [...byGame.values()].sort((a, b) => b.untilMs - a.untilMs);
  }, [links, waiting]);
}
