// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { useLibrary } from "@/features/library/library-context";
import * as api from "@/lib/tauri";
import { usePageVisible } from "@/lib/use-page-visible";
import { logFailure } from "@/lib/utils";
import { noteUsage } from "./usage-status";

/**
 * Reads play from the phone's usage history each time Vaultime comes to the
 * front, shows the sessions a read wrote and notes how far it counted.
 */
export function UsageReads() {
  const visible = usePageVisible();
  const { refresh } = useLibrary();

  useEffect(() => {
    if (!visible) return;
    let cancelled = false;
    api
      .usageAccess()
      .then(async (access) => {
        if (cancelled) return;
        noteUsage({ access });
        const read = await api.readUsage();
        if (cancelled) return;
        noteUsage({ countedUntilMs: read.read_until_ms });
        if (read.sessions > 0) void refresh();
      })
      .catch(logFailure("reading the usage history"));
    return () => {
      cancelled = true;
    };
  }, [visible, refresh]);

  return null;
}
