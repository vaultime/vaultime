// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Notice } from "@/components/layout/Page";
import { SYNC_FOLDER_WAIT_MS } from "@/lib/constants";

/**
 * Says, once `running` held for `SYNC_FOLDER_WAIT_MS`, that a step on the
 * sync folder still waits, as its folder stopped answering after the step
 * looked at it, and what to do.
 */
export function SlowStep({ running, className }: { running: boolean; className?: string }) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!running) return;
    const timer = setTimeout(() => setSlow(true), SYNC_FOLDER_WAIT_MS);
    return () => {
      clearTimeout(timer);
      setSlow(false);
    };
  }, [running]);
  return slow ? (
    <Notice tone="warning" className={className}>
      The sync folder has not answered for a while, so this step still waits. When its drive or share is away, connect
      it, and the step goes on.
    </Notice>
  ) : null;
}
