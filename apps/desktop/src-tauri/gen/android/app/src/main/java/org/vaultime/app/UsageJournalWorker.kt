// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import androidx.work.PeriodicWorkRequest
import androidx.work.Worker
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit

/**
 * Copies the usage history of the phone games into the usage journal once a
 * day, see [JournalCopy], with no constraint, so a day offline still keeps
 * it.
 */
class UsageJournalWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
  override fun doWork(): Result {
    JournalCopy.copy(applicationContext)
    return Result.success()
  }

  companion object {
    private const val WORK_NAME = "vaultime-usage-journal"
    private val INTERVAL_MS = TimeUnit.DAYS.toMillis(1)

    /** The daily copy. */
    private fun daily(): PeriodicWorkRequest =
      // The builder itself, as the inline one of the library cannot be
      // inlined into the app's older bytecode.
      PeriodicWorkRequest.Builder(UsageJournalWorker::class.java, INTERVAL_MS, TimeUnit.MILLISECONDS).build()

    /**
     * Runs the copy once a day from now on. Asking again changes nothing,
     * but where a clock set back left the next run further off, see
     * [Periodic].
     */
    fun schedule(context: Context) {
      Periodic.schedule(context, WORK_NAME, INTERVAL_MS, false, ::daily)
    }

    /** Starts the daily copy anew where the clock set back left it waiting, then calls [done]. */
    fun followClock(context: Context, done: () -> Unit) {
      Periodic.schedule(context, WORK_NAME, INTERVAL_MS, true, ::daily, done)
    }
  }
}
