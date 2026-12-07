// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { pairingSyncAll } from "@/lib/tauri";
import { logFailure } from "@/lib/utils";

let running: Promise<void> | null = null;
let again = false;

/**
 * Syncs a phone with the computers it paired with. Asked while a sync runs,
 * it syncs once more after it, as a computer turns away a second sync of the
 * same device and the play that asked may have come after the backup that
 * one took. Resolves once no sync runs.
 */
export function syncPaired(): Promise<void> {
  if (running) {
    again = true;
    return running;
  }
  running = pairingSyncAll()
    .then(() => undefined, logFailure("syncing with the paired computers"))
    .finally(() => {
      running = null;
    })
    .then(() => {
      if (!again) return;
      again = false;
      return syncPaired();
    });
  return running;
}
