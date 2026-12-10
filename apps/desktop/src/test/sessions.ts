// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { MINUTE_MS } from "@/lib/constants";
import type { Session, SessionEvent } from "@/lib/types";

/** Local wall time as the ISO string the core stores. Months count from 1. */
export function at(year: number, month: number, day: number, hour = 0, minute = 0): string {
  return new Date(year, month - 1, day, hour, minute).toISOString();
}

/**
 * A closed session that started at `start` and ran for `minutes` by its
 * record, counting what its parts set aside or counted with another copy
 * leave of it, and play where that counts, unless told otherwise.
 */
export function session(start: string, minutes: number, overrides: Partial<Session> = {}): Session {
  const runtime = minutes * MINUTE_MS;
  const merged = {
    id: `session-${start}`,
    game_id: "game-1",
    device_id: "test",
    started_at_wall: start,
    ended_at_wall: new Date(new Date(start).getTime() + runtime).toISOString(),
    elapsed_monotonic_ms: runtime,
    record_active_ms: runtime,
    record_idle_ms: 0,
    record_runtime_ms: runtime,
    integrity_status: "local",
    closed_cleanly: true,
    set_aside_ms: 0,
    set_aside_active_ms: 0,
    set_aside_idle_ms: 0,
    copy_overlap_ms: 0,
    copy_overlap_active_ms: 0,
    copy_overlap_idle_ms: 0,
    ...overrides,
  };
  const counted = {
    counted_runtime_ms: overrides.counted_runtime_ms ?? merged.record_runtime_ms - merged.set_aside_ms - merged.copy_overlap_ms,
    counted_active_ms:
      overrides.counted_active_ms ?? merged.record_active_ms - merged.set_aside_active_ms - merged.copy_overlap_active_ms,
    counted_idle_ms: overrides.counted_idle_ms ?? merged.record_idle_ms - merged.set_aside_idle_ms - merged.copy_overlap_idle_ms,
  };
  return {
    ...merged,
    ...counted,
    counts_as_play:
      overrides.counts_as_play ?? (counted.counted_runtime_ms > 0 || (!merged.ended_at_wall && merged.copy_overlap_ms === 0)),
  };
}

export function event(sessionId: string, type: string, payload: Record<string, unknown>): SessionEvent {
  return {
    id: `${sessionId}-${type}`,
    session_id: sessionId,
    sequence: 1,
    event_type: type,
    event_time_wall: "2026-09-29T20:00:00Z",
    event_time_monotonic: null,
    payload_json: JSON.stringify(payload),
    hash_prev: null,
    hash_self: null,
    signature: null,
  };
}
