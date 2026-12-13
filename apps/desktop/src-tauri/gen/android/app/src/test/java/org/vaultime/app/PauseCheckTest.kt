// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import androidx.core.content.UnusedAppRestrictionsConstants
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeoutException
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class PauseCheckTest {
  private fun answered(status: Int) = CompletableFuture.completedFuture(status)

  @Test
  fun androidElevenIsNeverAsked() {
    assertFalse(PauseCheck.pauses(30, TIMEOUT_MS) { fail("asked androidx"); CompletableFuture() })
    assertFalse(PauseCheck.pauses(29, TIMEOUT_MS) { fail("asked androidx"); CompletableFuture() })
  }

  @Test
  fun pausesAsAndroidWould() {
    // From Android 12 on, by what androidx answers.
    assertTrue(PauseCheck.pauses(31, TIMEOUT_MS) { answered(UnusedAppRestrictionsConstants.API_31) })
    assertFalse(PauseCheck.pauses(35, TIMEOUT_MS) { answered(UnusedAppRestrictionsConstants.DISABLED) })
    assertFalse(PauseCheck.pauses(35, TIMEOUT_MS) { answered(UnusedAppRestrictionsConstants.FEATURE_NOT_AVAILABLE) })
  }

  @Test(timeout = 10_000)
  fun missingAnswerFailsInTime() {
    assertThrows(TimeoutException::class.java) {
      PauseCheck.pauses(36, TIMEOUT_MS) { CompletableFuture() }
    }
  }

  private companion object {
    const val TIMEOUT_MS = 50L
  }
}
