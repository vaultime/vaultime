// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Keeping a secret out of screenshots while it shows.

import { protectWindow } from "@/lib/tauri";
import { describeError } from "@/lib/utils";

/**
 * Takes a hold on the window's protection before `what`, a secret, shows,
 * see `protectWindow`. Says why the secret stays hidden until the player
 * shows it anyway, null while the window is kept out of screenshots,
 * recordings and shared screens. The hold is taken either way, so the
 * caller lets go of it with `protectWindow(false)` as always.
 */
export async function holdProtection(what: string): Promise<string | null> {
  try {
    if (await protectWindow(true)) return null;
    return `This system cannot keep the window out of screenshots, recordings and shared screens, so ${what} stays hidden.`;
  } catch (error) {
    return `Vaultime could not keep the window out of screenshots, recordings and shared screens, so ${what} stays hidden. ${describeError(error).replace(/\.?$/, ".")}`;
  }
}
