// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useSyncExternalStore } from "react";
import type { WaitingPlay } from "@/lib/types";

/** What the pages know of the phone's reads of its usage history. */
export interface UsageStatus {
  /** Whether Vaultime may read the usage history, null until it asked. */
  access: boolean | null;
  /** Up to when play is counted, in milliseconds since 1970, null before the first read counted any. */
  countedUntilMs: number | null;
  /** Play the last read held open, as it may still go on. */
  waiting: WaitingPlay[];
}

let status: UsageStatus = { access: null, countedUntilMs: null, waiting: [] };
const listeners = new Set<() => void>();

/** Notes what a check or a read found, for every page that shows it. */
export function noteUsage(next: Partial<UsageStatus>) {
  status = { ...status, ...next };
  for (const listener of listeners) listener();
}

function subscribe(onChange: () => void) {
  listeners.add(onChange);
  return () => listeners.delete(onChange);
}

/** The status of the reads, which follows each new one. */
export function useUsageStatus(): UsageStatus {
  return useSyncExternalStore(
    subscribe,
    () => status,
    () => status,
  );
}
