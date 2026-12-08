// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { DEVICE } from "@/lib/platform";
import { formatSessionStart } from "@/lib/time";
import type { PairedDevice } from "@/lib/types";

/** The first address a pairing's QR code names, as `ip:port`. */
export function firstAddressOf(text: string): string | null {
  try {
    return new URL(text).searchParams.get("a")?.split(",")[0] || null;
  } catch {
    return null;
  }
}

/** Why the backup a paired device handed over waits for the player. */
export const WAITING: Record<NonNullable<PairedDevice["waiting"]>, string> = {
  new_key: `Its newest backup brings a key this ${DEVICE} does not know yet, so it waits for you.`,
  failing: "Its newest backup has sessions that fail their check, so it waits for you.",
};

/** The name a paired device goes by, or what it is when it gave none. */
export function pairedName(device: Pick<PairedDevice, "name" | "platform">): string {
  if (device.name) return device.name;
  return device.platform === "android" ? "A phone" : "A computer";
}

/** What the row of a paired device says about it. */
export function pairedHint(device: PairedDevice): string {
  const parts = [];
  if (device.removed === "there") return `It removed this ${DEVICE}, so the pairing ended here too.`;
  if (device.removed === "here") {
    parts.push(
      device.role === "guest"
        ? "Removing. It hears so on its next sync, and the pairing ends there too."
        : "Removing. Vaultime tells it so the next time it reaches it, and the pairing ends there too.",
    );
    if (device.last_error) parts.push(`The last try failed: ${device.last_error}`);
    return parts.join(" ");
  }
  if (device.waiting) parts.push(WAITING[device.waiting]);
  if (device.last_error) parts.push(`The last sync failed: ${device.last_error}`);
  parts.push(device.last_sync ? `Last sync: ${formatSessionStart(device.last_sync)}.` : "Not synced yet.");
  return parts.join(" ");
}
