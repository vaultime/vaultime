// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { useLibrary } from "@/features/library/library-context";
import { syncPaired } from "@/features/settings/paired-sync";
import { USAGE_JOIN_GAP_MS, USAGE_LATER_READ_SLACK_MS } from "@/lib/constants";
import { CAN } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { usePageVisible } from "@/lib/use-page-visible";
import { logFailure } from "@/lib/utils";
import { noteUsage, useUsageStatus } from "./usage-status";

/**
 * Reads play from the phone's usage history each time Vaultime comes to the
 * front, shows the sessions a read wrote and notes how far it counted. Play
 * a read held back is read again once its gap is over, if Vaultime is still
 * in front, so it goes into the journal without leaving and coming back.
 * Play a read wrote goes to the paired computers at once.
 */
export function UsageReads() {
  const visible = usePageVisible();
  const { refresh } = useLibrary();
  const { waiting } = useUsageStatus();
  // Each later read is a new round of the read below.
  const [round, setRound] = useState(0);
  const dueMs = waiting.length > 0 ? Math.max(...waiting.map((play) => play.until_ms)) + USAGE_JOIN_GAP_MS : null;

  useEffect(() => {
    if (!visible || dueMs === null) return;
    const timer = setTimeout(
      () => setRound((last) => last + 1),
      Math.max(0, dueMs - Date.now()) + USAGE_LATER_READ_SLACK_MS,
    );
    return () => clearTimeout(timer);
  }, [visible, dueMs]);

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
      if (done.sessions === 0) return;
      void refresh();
      if (CAN.pairDevices) void syncPaired();
    };
    read().catch(logFailure("reading the usage history"));
    return () => {
      cancelled = true;
    };
  }, [visible, refresh, round]);

  return null;
}
