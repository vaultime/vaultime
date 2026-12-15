// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkManager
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

    /** Runs the copy once a day from now on. Asking again changes nothing. */
    fun schedule(context: Context) {
      // The builder itself, as the inline one of the library cannot be
      // inlined into the app's older bytecode.
      val request = PeriodicWorkRequest.Builder(UsageJournalWorker::class.java, 1, TimeUnit.DAYS).build()
      WorkManager.getInstance(context)
        .enqueueUniquePeriodicWork(WORK_NAME, ExistingPeriodicWorkPolicy.UPDATE, request)
    }
  }
}
