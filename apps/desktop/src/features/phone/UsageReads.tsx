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
    const read = async () => {
      // A check that fails leaves the read to try anyway.
      const access = await api.usageAccess().catch((error: unknown) => {
        logFailure("checking usage access")(error);
        return null;
      });
      if (cancelled) return;
      if (access !== null) noteUsage({ access });
      const done = await api.readUsage();
      if (cancelled) return;
      noteUsage({ countedUntilMs: done.read_until_ms, waiting: done.waiting });
      if (done.sessions > 0) void refresh();
    };
    read().catch(logFailure("reading the usage history"));
    return () => {
      cancelled = true;
    };
  }, [visible, refresh]);

  return null;
}
