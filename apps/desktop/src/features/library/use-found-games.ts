// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { dialogOpen } from "@/features/shell/shortcuts";
import { offeredPaths } from "@/lib/found-games";
import { CAN } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { NewGames } from "@/lib/types";
import { useOnShown, usePageVisible } from "@/lib/use-page-visible";

/**
 * The games the core found, asked for only as the window comes on screen or
 * in front, so the dialog never opens by itself while the player uses the
 * window, and never over another dialog: one that is open then leaves them
 * for the next time. A dismissal holds until then too, also one whose keep
 * failed. The offer comes first, the added games once it closes. Added games
 * wait in the core across a restart until the player answered, and offered
 * ones are remembered as they are shown, so they come once. A build that
 * watches no programs finds none.
 */
export function useFoundGames(otherDialogOpen: boolean): { found: NewGames | null; dismiss: () => void } {
  const visible = usePageVisible();
  const [found, setFound] = useState<NewGames | null>(null);
  const shownOnce = useRef(false);

  function look() {
    if (found || otherDialogOpen || dialogOpen() || !CAN.watchPrograms) return;
    void (async () => {
      try {
        const next = await api.listFoundGames();
        // A dialog the player opened meanwhile keeps them for the next time.
        if ((next.games.length === 0 && next.added.length === 0) || dialogOpen()) return;
        setFound(next);
        if (next.games.length > 0) await api.rememberOfferedGames(offeredPaths(next.games));
      } catch (error) {
        console.warn("found games not shown", error);
      }
    })();
  }
  const lookAtFirstShow = useEffectEvent(look);

  // The first time the window shows, also after a start in the tray.
  useEffect(() => {
    if (!visible || shownOnce.current) return;
    shownOnce.current = true;
    lookAtFirstShow();
  }, [visible]);
  useOnShown(look);

  // Closing the offer leads to the added games, closing those ends it.
  const dismiss = useCallback(
    () =>
      setFound((current) =>
        current && current.games.length > 0 && current.added.length > 0 ? { ...current, games: [] } : null,
      ),
    [],
  );
  return { found, dismiss };
}
