// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { useLibrary } from "@/features/library/library-context";
import * as api from "@/lib/tauri";
import { usePageVisible } from "@/lib/use-page-visible";
import { logFailure } from "@/lib/utils";

/**
 * Reads play from the phone's usage history each time Vaultime comes to the
 * front, and shows the sessions a read wrote.
 */
export function UsageReads() {
  const visible = usePageVisible();
  const { refresh } = useLibrary();

  useEffect(() => {
    if (!visible) return;
    let cancelled = false;
    api
      .readUsage()
      .then((read) => {
        if (!cancelled && read.sessions > 0) void refresh();
      })
      .catch(logFailure("reading the usage history"));
    return () => {
      cancelled = true;
    };
  }, [visible, refresh]);

  return null;
}
