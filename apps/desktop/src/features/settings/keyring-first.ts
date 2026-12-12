// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { unlockSyncFolderKey } from "@/lib/tauri";
import { coreErrorKind } from "@/lib/utils";

/**
 * Reads the sync folder's key as the player before a step that reads it so
 * too, which then finds it held, so a keyring prompt waits before the step
 * and the slow notice times only the step. A store that stayed locked, as
 * after a dismissed prompt, ends a step that `needsKey` with its message.
 * Every other failure, and a locked store before a step that may go on
 * without the key, as a pick of a plain folder, leaves the step to read
 * again and decide.
 */
export async function keyringFirst(needsKey = true): Promise<void> {
  try {
    await unlockSyncFolderKey();
  } catch (error) {
    if (needsKey && coreErrorKind(error) === "locked") throw error;
  }
}
