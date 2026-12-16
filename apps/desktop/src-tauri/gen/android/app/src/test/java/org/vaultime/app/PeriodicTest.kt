// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.util.concurrent.TimeUnit
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PeriodicTest {
  private val hour = TimeUnit.HOURS.toMillis(1)
  private val ranAt = 1_800_000_000_000L

  @Test
  fun onTimeWorkKept() {
    // Right after a run, and late, as Android holds it back.
    assertFalse(Periodic.ranAhead(ranAt + hour, ranAt, hour))
    assertFalse(Periodic.ranAhead(ranAt + hour, ranAt + 3 * hour, hour))
    // A small set back waits a little longer than an interval.
    assertFalse(Periodic.ranAhead(ranAt + hour, ranAt - hour / 2, hour))
  }

  @Test
  fun clockSetBackRestarts() {
    // The hourly run last ran on a clock days ahead of the one now.
    val daysBack = ranAt - TimeUnit.DAYS.toMillis(4)
    assertTrue(Periodic.ranAhead(ranAt + hour, daysBack, hour))
    assertTrue(Periodic.ranAhead(ranAt + TimeUnit.DAYS.toMillis(1), daysBack, TimeUnit.DAYS.toMillis(1)))
  }
}
