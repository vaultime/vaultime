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
  fun firstCopyGoesBackFully() {
    // As far back as Android keeps, also where the kept place does not read.
    assertEquals(CopyStart(NOW - KEPT_MS, clock), start(null, clock))
    assertEquals(CopyStart(NOW - KEPT_MS, clock), start("not a time", clock))
  }

  @Test
  fun followsClockSetsWithinStart() {
    // A clock set ahead and back within one start of the phone.
    val kept = CopiedUntil.line(NOW, clock)
    assertEquals(CopyStart(NOW + DAY, set(DAY)), start(kept, set(DAY), NOW + DAY + HOUR))
    assertEquals(CopyStart(NOW - HOUR, set(-HOUR)), start(kept, set(-HOUR), NOW + HOUR))
  }

  @Test
  fun skipLeavesNoPlaceAhead() {
    // A copy made while the clock skipped ahead, read once the clock is back.
    val skipped = set(DAY)
    val kept = CopiedUntil.line(NOW + DAY, skipped)
    assertEquals(CopyStart(NOW, clock), start(kept, clock, NOW + HOUR))
  }

  @Test
  fun driftKeepsPlaceAndClock() {
    // A second and a half of drift, beside three seconds that count as a set.
    val kept = CopiedUntil.line(NOW, clock)
    assertEquals(CopyStart(NOW, clock), start(kept, set(1_500), NOW + HOUR))
    assertEquals(CopyStart(NOW + 3_000, set(3_000)), start(kept, set(3_000), NOW + HOUR))
  }

  @Test
  fun restartMovesNothing() {
    // A phone without a count of starts moves nothing either.
    val kept = CopiedUntil.line(NOW, clock)
    val restarted = PhoneClock(BOOT + 1, NOW + HOUR)
    assertEquals(CopyStart(NOW, restarted), start(kept, restarted, NOW + 2 * HOUR))
    assertEquals(CopyStart(NOW, null), start(kept, null, NOW + 2 * HOUR))
    assertEquals(CopyStart(NOW, clock), start(CopiedUntil.line(NOW, null), clock, NOW + HOUR))
  }

  @Test
  fun followsASetAcrossARestart() {
    val restarted = PhoneClock(BOOT + 1, NOW + DAY)
    val log = listOf(
      ClockLog.Line(ClockLog.START, BOOT, clock.startedMs, 0),
      ClockLog.Line(ClockLog.SET, BOOT, clock.startedMs + DAY, HOUR),
      ClockLog.Line(ClockLog.START, BOOT + 1, restarted.startedMs, 0),
    )
    val kept = CopiedUntil.line(NOW, clock)
    val later = NOW + 2 * DAY
    assertEquals(CopyStart(NOW + DAY, restarted), CopiedUntil.start(kept, restarted, later, NOW - KEPT_MS, log))
    // Without the start of the new boot the log cannot tell, so the place stays.
    assertEquals(CopyStart(NOW, restarted), CopiedUntil.start(kept, restarted, later, NOW - KEPT_MS, log.dropLast(1)))
  }

  @Test
  fun futurePlaceCountsAsNone() {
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
