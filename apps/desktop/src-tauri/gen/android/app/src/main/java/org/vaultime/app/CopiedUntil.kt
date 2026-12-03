// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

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
   * that left [kept], never before [oldestMs]. Within one start of the phone
   * the place moves as far as the clock was set since, as Android moved its
   * history, and the copy counts in the kept clock while the phone's lies
   * no more than [PhoneClock.CLOCK_SET_MS] from it. A place past [nowMs],
   * left by a clock that ran ahead, counts as none.
   */
  fun start(kept: String?, clock: PhoneClock?, nowMs: Long, oldestMs: Long): CopyStart {
    val parts = kept?.trim()?.split(' ').orEmpty().map { it.toLongOrNull() }
    val place = parts.getOrNull(0)
    val boot = parts.getOrNull(1)
    val startedMs = parts.getOrNull(2)
    val earlier = if (boot != null && startedMs != null) PhoneClock(boot, startedMs) else null
    val set = if (clock != null && earlier != null) clock.setSince(earlier) else null
    val since = place?.plus(set ?: 0L)?.takeIf { it <= nowMs }
    return CopyStart(since?.coerceAtLeast(oldestMs) ?: oldestMs, if (set == 0L) earlier else clock)
  }

  /** The line a copy up to [nowMs] that counted in [clock] leaves for the next. */
  fun line(nowMs: Long, clock: PhoneClock?): String =
    listOfNotNull(nowMs, clock?.boot, clock?.startedMs).joinToString(" ")
}
