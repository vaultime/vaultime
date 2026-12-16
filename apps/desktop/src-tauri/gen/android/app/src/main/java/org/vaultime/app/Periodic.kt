// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import android.util.Log
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkInfo
import androidx.work.WorkManager
import java.util.concurrent.Executor

/**
 * Keeps a periodic work of WorkManager on time across a clock set back.
 * WorkManager runs a periodic work an interval after its last run by the
 * wall clock, so a clock set back since leaves the work waiting until the
 * clock gets there again, days for a clock that ran days ahead, while the
 * usage history Android keeps runs out. Such a work starts anew, which runs
 * it at once.
 */
object Periodic {
  /**
   * How many of its intervals ahead a work's next run may lie before it
   * counts as left by a clock that ran ahead, as only a clock set back
   * since the last run puts it further than one.
   */
  const val AHEAD_INTERVALS = 2L

  /** Whether a work due at [nextRunMs] that runs every [intervalMs] waits for a clock that ran ahead, with the clock at [nowMs]. */
  fun ranAhead(nextRunMs: Long, nowMs: Long, intervalMs: Long): Boolean = nextRunMs - nowMs > AHEAD_INTERVALS * intervalMs

  /**
   * Schedules [request], which runs every [intervalMs], as the unique work
   * [name]: in place, keeping when it runs next, or anew where it waits for
   * a clock that ran ahead. With [onlyAhead] it changes nothing else, as
   * when the clock was set. Calls [done] once WorkManager kept it, as
   * Android may stop the process of a receiver that is done.
   */
  fun schedule(
    context: Context,
    name: String,
    intervalMs: Long,
    onlyAhead: Boolean,
    request: () -> PeriodicWorkRequest,
    done: () -> Unit = {},
  ) {
    val manager = WorkManager.getInstance(context)
    val infos = manager.getWorkInfosForUniqueWork(name)
    // On the thread that did the work, as it is done by then.
    val atOnce = Executor(Runnable::run)
    infos.addListener(
      {
        val ahead = try {
          val now = System.currentTimeMillis()
          infos.get().any { it.state == WorkInfo.State.ENQUEUED && ranAhead(it.nextScheduleTimeMillis, now, intervalMs) }
        } catch (error: Exception) {
          Log.w(LOG_TAG, "could not read when $name runs: ${error.message ?: error.javaClass.name}")
          false
        }
        val policy = when {
          ahead -> ExistingPeriodicWorkPolicy.CANCEL_AND_REENQUEUE
          onlyAhead -> null
          else -> ExistingPeriodicWorkPolicy.UPDATE
        }
        if (ahead) {
          Log.i(LOG_TAG, "$name waited for a clock that ran ahead, so it starts anew")
        }
        if (policy == null) {
          done()
        } else {
          manager.enqueueUniquePeriodicWork(name, policy, request()).result.addListener(done, atOnce)
        }
      },
      atOnce,
    )
  }
}
