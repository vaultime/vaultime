// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { useSettings } from "@/features/settings/settings-context";
import { SyncFolderContext } from "@/features/settings/sync-folder-context";
import { SYNC_FOLDER_CHECK_MS } from "@/lib/constants";
import { warn } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { useOnShown } from "@/lib/use-page-visible";
import type { AutoMerge } from "@/lib/types";
import { describeError } from "@/lib/utils";

/**
 * Brings in the newer sync folder backups of the PCs merged here before, at
 * start, every hour, when the window shows again and after a restore, and
 * keeps the ones that wait for the player. The core tells the library when
 * sessions came in.
 */
export function SyncFolderProvider({ children }: { children: ReactNode }) {
  const [waiting, setWaiting] = useState<AutoMerge[]>([]);
  const { reloads } = useSettings();

  const check = useCallback(() => {
    api
      .mergeDueSyncBackups()
      .then((done) => setWaiting(done.filter((merge) => merge.outcome !== "merged")))
      // The next check tries again, a sync folder that is away comes back.
      .catch((error) => void warn(`automatic merge from the sync folder failed: ${describeError(error)}`));
  }, []);

  useEffect(() => {
    const first = window.setTimeout(check, 0);
    const timer = window.setInterval(check, SYNC_FOLDER_CHECK_MS);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [check]);
  useOnShown(check);
  // A restore brings back an older history, so the newer play of the other
  // PCs comes in at once.
  useEffect(() => {
    if (reloads > 0) check();
  }, [reloads, check]);

  const value = useMemo(() => ({ waiting }), [waiting]);
  return <SyncFolderContext.Provider value={value}>{children}</SyncFolderContext.Provider>;
}
