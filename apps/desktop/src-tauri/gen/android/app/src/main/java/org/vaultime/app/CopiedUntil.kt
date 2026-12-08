// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import org.json.JSONObject

/** Where a copy of the usage history starts, and the clock it counts in. */
data class CopyStart(val fromMs: Long, val clock: PhoneClock?)

/**
 * Where the daily copy of the usage history stopped, kept as one line: the
 * time, then the count of starts and the start of the clock it counted in,
 * where the phone told them.
 */
object CopiedUntil {
  /**
   * Where a copy at [nowMs] with the phone's [clock] starts after the one
   * that left [kept], never before [oldestMs]. The place moves as far as the
   * clock was set since, as Android moved its history, within one start of
   * the phone and across the restarts the clock log [log] follows, so no
   * copy skips or repeats play. Where the log cannot tell, the place stays.
   * The copy counts in the kept clock while the phone's lies no more than
   * [PhoneClock.CLOCK_SET_MS] from it in the same start. A place past
   * [nowMs], left by a clock that ran ahead, counts as none.
   */
  fun start(
    kept: String?,
    clock: PhoneClock?,
    nowMs: Long,
    oldestMs: Long,
    log: List<ClockLog.Line?> = emptyList(),
  ): CopyStart {
    val parts = kept?.trim()?.split(' ').orEmpty().map { it.toLongOrNull() }
    val place = parts.getOrNull(0)
    val boot = parts.getOrNull(1)
    val startedMs = parts.getOrNull(2)
    val earlier = if (boot != null && startedMs != null) PhoneClock(boot, startedMs) else null
    val set = if (clock != null && earlier != null) ClockLog.setSince(log, clock, earlier) else null
    val since = place?.plus(set ?: 0L)?.takeIf { it <= nowMs }
    val counts = if (set == 0L && earlier?.boot == clock?.boot) earlier else clock
    return CopyStart(since?.coerceAtLeast(oldestMs) ?: oldestMs, counts)
  }

  /** Notes on a copied [event] the [clock] it was copied in, as the core reads it. */
  fun note(event: JSONObject, clock: PhoneClock) {
    event.put(COPIED_IN, JSONObject().put(BOOT, clock.boot).put(STARTED_MS, clock.startedMs))
  }

  // The field of a copied event with its clock and the names in it, the
  // same as `copied_in` of `RawUsageEvent` and the fields of `PhoneClock` in
  // the core, which a test checks.
  const val COPIED_IN = "copied_in"
  const val BOOT = "boot"
  const val STARTED_MS = "started_ms"

  /** The line a copy up to [nowMs] that counted in [clock] leaves for the next. */
  fun line(nowMs: Long, clock: PhoneClock?): String =
    listOfNotNull(nowMs, clock?.boot, clock?.startedMs).joinToString(" ")
}
