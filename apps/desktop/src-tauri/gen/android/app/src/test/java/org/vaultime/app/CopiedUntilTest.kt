// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import org.junit.Assert.assertEquals
import org.junit.Test

class CopiedUntilTest {
  private val clock = PhoneClock(BOOT, NOW - HOUR)

  private fun start(kept: String?, clock: PhoneClock?, nowMs: Long = NOW) =
    CopiedUntil.start(kept, clock, nowMs, nowMs - KEPT_MS)

  private fun set(by: Long) = clock.copy(startedMs = clock.startedMs + by)

  @Test
  fun aFirstCopyGoesBackAsFarAsAndroidKeeps() {
    assertEquals(CopyStart(NOW - KEPT_MS, clock), start(null, clock))
    assertEquals(CopyStart(NOW - KEPT_MS, clock), start("not a time", clock))
  }

  @Test
  fun followsAClockSetAheadAndBackWithinOneStart() {
    val kept = CopiedUntil.line(NOW, clock)
    assertEquals(CopyStart(NOW + DAY, set(DAY)), start(kept, set(DAY), NOW + DAY + HOUR))
    assertEquals(CopyStart(NOW - HOUR, set(-HOUR)), start(kept, set(-HOUR), NOW + HOUR))
  }

  @Test
  fun aCopyInATimeSkipLeavesNoPlaceAheadOnceTheClockIsBack() {
    val skipped = set(DAY)
    val kept = CopiedUntil.line(NOW + DAY, skipped)
    assertEquals(CopyStart(NOW, clock), start(kept, clock, NOW + HOUR))
  }

  @Test
  fun secondsOfDriftMoveNothingAndKeepTheClock() {
    val kept = CopiedUntil.line(NOW, clock)
    assertEquals(CopyStart(NOW, clock), start(kept, set(1_500), NOW + HOUR))
    assertEquals(CopyStart(NOW + 3_000, set(3_000)), start(kept, set(3_000), NOW + HOUR))
  }

  @Test
  fun aRestartOrAPhoneWithoutACountMovesNothing() {
    val kept = CopiedUntil.line(NOW, clock)
    val restarted = PhoneClock(BOOT + 1, NOW + HOUR)
    assertEquals(CopyStart(NOW, restarted), start(kept, restarted, NOW + 2 * HOUR))
    assertEquals(CopyStart(NOW, null), start(kept, null, NOW + 2 * HOUR))
    assertEquals(CopyStart(NOW, clock), start(CopiedUntil.line(NOW, null), clock, NOW + HOUR))
  }

  @Test
  fun aPlacePastNowCountsAsNone() {
    val kept = CopiedUntil.line(NOW + DAY, clock)
    assertEquals(NOW - KEPT_MS, start(kept, clock).fromMs)
  }

  @Test
  fun keepsThePlaceAsOneLine() {
    assertEquals("$NOW $BOOT ${NOW - HOUR}", CopiedUntil.line(NOW, clock))
    assertEquals("$NOW", CopiedUntil.line(NOW, null))
  }

  private companion object {
    const val BOOT = 4L
    const val NOW = 1_796_000_000_000L
    const val HOUR = 3_600_000L
    const val DAY = 24 * HOUR
    const val KEPT_MS = 10 * DAY
  }
}
