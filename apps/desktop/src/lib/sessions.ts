// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { Session } from "@/lib/types";

/**
 * Whether a session is play, as the core's `counts_as_play` tells it: one
 * that adds time to the totals, or an open one all of whose time is its
 * own, as one that just started. A copy whose time all counts in another
 * copy is none, nor is a finished session whose time was all taken out. It
 * stays in the history as no play.
 */
export function countsAsPlay(session: Session): boolean {
  return session.counted_runtime_ms > 0 || (!session.ended_at_wall && session.counted_runtime_ms === session.runtime_ms);
}
