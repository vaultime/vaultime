// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import android.os.SystemClock
import android.provider.Settings
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.Data
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequest
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.json.JSONObject

/**
 * Backs up, syncs and merges while Vaultime is closed, hourly as Android
 * allows and once after Vaultime left the screen, only with a network and a
 * battery that is not low. It copies the usage journal as the daily worker
 * does and hands the core one pass while play a copy brought waits for one,
 * after Vaultime left or while work is owed, in the app's process, on the
 * core the window shares. It shows nothing: no notification, no foreground
 * service and no expedited work, which Android below 12 shows with one.
 */
class PhoneSyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
  /**
   * Set once WorkManager stopped this run, which the pass looks at before
   * each step, also when the stop came before the pass began.
   */
  private val stopped = AtomicBoolean(false)

  override fun doWork(): Result {
    val context = applicationContext
    val inFront = ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
    // Nothing to copy either while the page reads.
    val copied = if (inFront) null else JournalCopy.copy(context)
    val afterClosing = inputData.getBoolean(AFTER_CLOSING, false)
    val waiting = copied?.waiting
    val runs = PassGate.runs(inFront, waiting != null, retry = runAttemptCount > 0, afterClosing = afterClosing)
    if (!runs) {
      return Result.success()
    }
    val outcome = PhoneSync.pass(context, context.dataDir.absolutePath, snapshot(context, copied), stopped)
    if (waiting != null && PassGate.handedOn(outcome)) {
      JournalCopy.passed(context, waiting)
    }
    return PassGate.result(outcome, runAttemptCount)
  }

  override fun onStopped() {
    stopped.set(true)
  }

  companion object {
    // How often the pass runs, which Android stretches by how often the
    // player opens Vaultime, and how long it waits before it tries owed
    // work again, doubled each time.
    const val PASS_INTERVAL_SECS = 3600L
    const val PASS_RETRY_SECS = 300L

    // How long after Vaultime left the screen the pass runs once, the same
    // as PHONE_CLOUD_BACKUP_INTERVAL_SECS in the core's constants.rs, which
    // a test checks, as a backup just before Vaultime closed makes a pass
    // sooner find the next one not due yet.
    const val AFTER_CLOSING_SECS = 1200L

    private const val WORK_NAME = "vaultime-phone-sync"
    private const val AFTER_CLOSING_WORK = "vaultime-phone-sync-after-closing"
    private const val AFTER_CLOSING = "afterClosing"

    /** Whether this process watches Vaultime leave the screen. */
    private val watching = AtomicBoolean(false)

    /**
     * What the core reads with: the journal holds every event up to where
     * [copied] ended, and the phone's clock went into the clock log first.
     * Without a copy, as without usage access, the core reads nothing.
     */
    private fun snapshot(context: Context, copied: JournalCopy.Copied?): String {
      ClockNotes.note(context, ClockLog.Heard.LOOK)
      val wallMs = System.currentTimeMillis()
      val clock = JSONObject().put("wallMs", wallMs).put("sinceBootMs", SystemClock.elapsedRealtime())
      UsageHistory.bootCount(context)?.let { clock.put("boot", it) }
      val snapshot = JSONObject()
        .put("access", copied != null)
        .put("nowMs", copied?.untilMs ?: wallMs)
        .put("clock", clock)
        .put("homeNetworks", HomeNetworks.of(context))
        .put("onLink", OnLinkPrefixes.of(context))
        .put("homeAllowed", NearbyDevices.granted(context))
      Settings.Secure.getString(context.contentResolver, Settings.Secure.ANDROID_ID)?.let { snapshot.put("phoneId", it) }
      return snapshot.toString()
    }

    /** What the pass needs: a network, as every step but the read uses one, and a battery that is not low. */
    fun constraints(): Constraints =
      Constraints.Builder()
        .setRequiredNetworkType(NetworkType.CONNECTED)
        .setRequiresBatteryNotLow(true)
        .build()

    /** The hourly run of the pass. */
    private fun hourly(): PeriodicWorkRequest =
      // The builder itself, as the inline one of the library cannot be
      // inlined into the app's older bytecode.
      PeriodicWorkRequest.Builder(PhoneSyncWorker::class.java, PASS_INTERVAL_SECS, TimeUnit.SECONDS)
        .setConstraints(constraints())
        .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, PASS_RETRY_SECS, TimeUnit.SECONDS)
        .build()

    /**
     * Runs the pass hourly from now on. Asking again changes nothing, but
     * where a clock set back left the next run further off, see [Periodic].
     */
    fun schedule(context: Context) {
      Periodic.schedule(context, WORK_NAME, TimeUnit.SECONDS.toMillis(PASS_INTERVAL_SECS), false, ::hourly)
    }

    /** Starts the hourly run anew where the clock set back left it waiting, then calls [done]. */
    fun followClock(context: Context, done: () -> Unit) {
      Periodic.schedule(context, WORK_NAME, TimeUnit.SECONDS.toMillis(PASS_INTERVAL_SECS), true, ::hourly, done)
    }

    /**
     * Runs the pass once [AFTER_CLOSING_SECS] after Vaultime leaves the
     * screen, from the last time it left, as the player may have just played
     * or changed something. Watches once a process, from the main thread.
     */
    fun watchClosing(context: Context) {
      if (!watching.compareAndSet(false, true)) {
        return
      }
      val app = context.applicationContext
      ProcessLifecycleOwner.get().lifecycle.addObserver(
        object : DefaultLifecycleObserver {
          override fun onStop(owner: LifecycleOwner) = afterClosing(app)
        },
      )
    }

    private fun afterClosing(context: Context) {
      val request = OneTimeWorkRequest.Builder(PhoneSyncWorker::class.java)
        .setInitialDelay(AFTER_CLOSING_SECS, TimeUnit.SECONDS)
        .setConstraints(constraints())
        .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, PASS_RETRY_SECS, TimeUnit.SECONDS)
        .setInputData(Data.Builder().putBoolean(AFTER_CLOSING, true).build())
        .build()
      WorkManager.getInstance(context)
        .enqueueUniqueWork(AFTER_CLOSING_WORK, ExistingWorkPolicy.REPLACE, request)
    }
  }
}
