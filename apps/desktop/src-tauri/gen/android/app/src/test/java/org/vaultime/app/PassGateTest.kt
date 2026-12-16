// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import androidx.work.ListenableWorker
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PassGateTest {
  @Test
  fun frontLeavesItToPage() {
    assertFalse(PassGate.runs(inFront = true, playWaits = true, retry = true, afterClosing = true))
  }

  @Test
  fun runsForPlayOrOwedWork() {
    assertFalse(PassGate.runs(inFront = false, playWaits = false, retry = false, afterClosing = false))
    assertTrue(PassGate.runs(inFront = false, playWaits = true, retry = false, afterClosing = false))
    assertTrue(PassGate.runs(inFront = false, playWaits = false, retry = true, afterClosing = false))
    assertTrue(PassGate.runs(inFront = false, playWaits = false, retry = false, afterClosing = true))
  }

  @Test
  fun playWaitsUntilHandedOn() {
    assertTrue(PassGate.handedOn(PhoneSync.DONE))
    // Also once the tries of owed work ran out, as with a server at home
    // out of reach all day.
    assertFalse(PassGate.handedOn(PhoneSync.OWED))
    assertFalse(PassGate.handedOn(PhoneSync.WAITS))
    // Which waits for the next hourly run, not for a try soon after.
    assertEquals(ListenableWorker.Result.success(), PassGate.result(PhoneSync.WAITS, 0))
  }

  @Test
  fun owedWorkTriesAgain() {
    assertEquals(ListenableWorker.Result.retry(), PassGate.result(PhoneSync.OWED, 0))
    assertEquals(ListenableWorker.Result.retry(), PassGate.result(PhoneSync.OWED, PassGate.RETRIES - 1))
    assertEquals(ListenableWorker.Result.success(), PassGate.result(PhoneSync.DONE, 0))
  }

  @Test
  fun hourlyRunTakesOverRetries() {
    assertEquals(ListenableWorker.Result.success(), PassGate.result(PhoneSync.OWED, PassGate.RETRIES))
    // The waits double from the first, and all of them end before the next run.
    val waitsSecs = PhoneSyncWorker.PASS_RETRY_SECS * ((1L shl PassGate.RETRIES) - 1)
    assertTrue(waitsSecs < PhoneSyncWorker.PASS_INTERVAL_SECS)
  }

  @Test
  fun timesFitWorkManager() {
    assertTrue(PhoneSyncWorker.PASS_INTERVAL_SECS * MS_PER_SEC >= PeriodicWorkRequest.MIN_PERIODIC_INTERVAL_MILLIS)
    assertTrue(PhoneSyncWorker.PASS_RETRY_SECS * MS_PER_SEC >= WorkRequest.MIN_BACKOFF_MILLIS)
    assertTrue(PhoneSyncWorker.PASS_RETRY_SECS * MS_PER_SEC <= WorkRequest.MAX_BACKOFF_MILLIS)
  }

  private companion object {
    const val MS_PER_SEC = 1000L
  }
}
