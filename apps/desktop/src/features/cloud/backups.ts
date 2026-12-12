// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { BYTES_PER_KIB, CLOUD_BACKUPS_CACHE_KEY_PREFIX, SIZE_ONE_DECIMAL_BELOW } from "@/lib/constants";
import { formatLongDate } from "@/lib/time";
import type { CloudBackupRecord } from "@/lib/types";
import { plural } from "@/lib/words";

export function formatTimestamp(value: string | null | undefined) {
  if (!value) {
    return "Not set";
  }
  try {
    return formatLongDate(value);
  } catch {
    return value;
  }
}

export function formatByteSize(bytes: number) {
  if (bytes <= 0) {
    return "0 B";
  }

  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const exponent = Math.min(Math.floor(Math.log(bytes) / Math.log(BYTES_PER_KIB)), units.length - 1);
  const value = bytes / BYTES_PER_KIB ** exponent;
  return `${value.toFixed(value >= SIZE_ONE_DECIMAL_BELOW || exponent === 0 ? 0 : 1)} ${units[exponent]}`;
}

/** What a backup restores. Newer backups keep their artwork apart, stored once for all of them. */
export function backupSize(backup: CloudBackupRecord) {
  return formatByteSize(backup.size_bytes + (backup.metadata_json?.artwork_bytes ?? 0));
}

/** How many games and sessions a backup holds, as its summary says, or that Vaultime cannot read it. */
export function backupContents(backup: CloudBackupRecord): string {
  const games = backup.metadata_json?.games_count;
  const sessions = backup.metadata_json?.sessions_count;
  if (games === undefined || sessions === undefined) {
    return "Contents unknown";
  }
  return `${plural(games, "game")}, ${plural(sessions, "session")}`;
}

/** The PC a backup was made on, as the backup names it. The upload's client id is no PC id. */
export function backupSource(backup: CloudBackupRecord): string | null {
  return backup.metadata_json?.source_device_id ?? null;
}

/** A server address without its scheme, as the player would type it. */
export function formatServerAddress(value: string) {
  try {
    const url = new URL(value);
    return `${url.host}${url.pathname === "/" ? "" : url.pathname}`;
  } catch {
    return value.replace(/^https?:\/\//, "");
  }
}

function cacheKey(accountId: string) {
  return `${CLOUD_BACKUPS_CACHE_KEY_PREFIX}${accountId}`;
}

/** The backups the server listed last time, shown while it cannot be reached. */
export function loadCachedBackups(accountId: string): CloudBackupRecord[] | null {
  try {
    const raw = window.localStorage.getItem(cacheKey(accountId));
    if (!raw) {
      return null;
    }

    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as CloudBackupRecord[]) : null;
  } catch {
    return null;
  }
}

/** Keeps the list for those times. Storage that is full or blocked keeps none, and the list still shows. */
export function persistCachedBackups(accountId: string, backups: CloudBackupRecord[]) {
  try {
    window.localStorage.setItem(cacheKey(accountId), JSON.stringify(backups));
  } catch {
    // Without it, a server out of reach shows no list instead of the last one.
  }
}
