// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { syncPaired } from "@/features/settings/paired-sync";
import { CAN } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { logFailure } from "@/lib/utils";
import { noteUsage } from "./usage-status";

type Refresh = () => Promise<unknown>;

let running: Promise<void> | null = null;
/** How a read asked for while another ran shows what it wrote. */
let next: Refresh | null = null;

/**
 * Reads play from the phone's usage history and notes what the read found.
 * One read runs at a time, and one asked for meanwhile follows it, so each
 * starts where the one before it stopped and none is dropped. Play a read
 * wrote shows through `refresh` before the play it held back leaves, and
 * goes to the paired computers at once. Resolves once no read runs.
 */
export function readUsageHistory(refresh: Refresh): Promise<void> {
  if (running) {
    next = refresh;
    return running;
  }
  running = readOnce(refresh)
    .catch(logFailure("reading the usage history"))
    .finally(() => {
      running = null;
    })
    .then(() => {
      const following = next;
      next = null;
      return following ? readUsageHistory(following) : undefined;
    });
  return running;
}

async function readOnce(refresh: Refresh) {
  // A check that fails leaves the read to try anyway.
  const access = await api.usageAccess().catch((error: unknown) => {
    logFailure("checking usage access")(error);
    return null;
  });
  if (access !== null) noteUsage({ access });
  const done = await api.readUsage();
  if (done.sessions > 0) {
    await refresh().catch(logFailure("loading the library"));
    if (CAN.pairDevices) void syncPaired();
  }
  noteUsage({ countedUntilMs: done.read_until_ms, waiting: done.waiting });
}
