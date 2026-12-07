// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { useLibrary } from "@/features/library/library-context";
import { USAGE_JOIN_GAP_MS, USAGE_LATER_READ_SLACK_MS } from "@/lib/constants";
import { usePageVisible } from "@/lib/use-page-visible";
import { readUsageHistory } from "./usage-read";
import { useUsageStatus } from "./usage-status";

/**
 * Reads play from the phone's usage history each time Vaultime comes to the
 * front, shows the sessions a read wrote and notes how far it counted. Play
 * a read held back is read again once the gap of the game that stopped
 * first is over, if Vaultime is still in front, so each game goes into the
 * journal without leaving and coming back.
 */
export function UsageReads() {
  const visible = usePageVisible();
  const { refresh } = useLibrary();
  const { waiting } = useUsageStatus();
  // Each later read is a new round of the read below.
  const [round, setRound] = useState(0);
  const dueMs = waiting.length > 0 ? Math.min(...waiting.map((play) => play.until_ms)) + USAGE_JOIN_GAP_MS : null;

  useEffect(() => {
    if (!visible || dueMs === null) return;
    const timer = setTimeout(
      () => setRound((last) => last + 1),
      Math.max(0, dueMs - Date.now()) + USAGE_LATER_READ_SLACK_MS,
    );
    return () => clearTimeout(timer);
  }, [visible, dueMs]);

  // A read that ends after Vaultime went behind other apps still counts.
  useEffect(() => {
    if (visible) void readUsageHistory(refresh);
  }, [visible, refresh, round]);

  return null;
}
