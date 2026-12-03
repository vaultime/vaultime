// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import kotlin.math.abs

/**
 * Which start of the phone something ran in, by Android's count of them,
 * and when the phone started by its wall clock then, which only setting the
 * clock moves. The same as `PhoneClock` in the core's usage/clock.rs.
 */
data class PhoneClock(val boot: Long, val startedMs: Long) {
  /**
   * How far the clock was set since [earlier], as far as Android moved its
   * stored usage history: nothing for a change it leaves alone, null when
   * the phone started again since, as nothing tells how far then.
   */
  fun setSince(earlier: PhoneClock): Long? {
    if (boot != earlier.boot) return null
    val set = startedMs - earlier.startedMs
    return if (abs(set) > CLOCK_SET_MS) set else 0L
  }

  companion object {
    // Android moves its history only for a larger change. The same as
    // USAGE_CLOCK_SET_MS in the core's constants.rs, which a test checks.
    const val CLOCK_SET_MS = 2000L
  }
}
