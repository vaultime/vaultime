// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import android.util.Log
import java.io.File
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Notes in the clock log when the phone started and when its clock was
 * set, which Android tells Vaultime also while it is closed. A set also
 * starts the periodic work anew where the clock went back past its next
 * run, see [Periodic]. It opens no window and decides nothing about play,
 * like the daily copy.
 */
class ClockReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val heard = when (intent.action) {
      Intent.ACTION_BOOT_COMPLETED -> ClockLog.Heard.BOOT
      Intent.ACTION_TIME_CHANGED -> ClockLog.Heard.TIME_SET
      // The mark of the alarm below, which never comes in practice.
      else -> return
    }
    ClockNotes.note(context, heard)
    if (heard == ClockLog.Heard.TIME_SET) {
      // After the note, so a copy the new work runs follows the set.
      val pending = goAsync()
      val left = AtomicInteger(FOLLOWING_WORKS)
      val done = { if (left.decrementAndGet() == 0) pending.finish() }
      PhoneSyncWorker.followClock(context, done)
      UsageJournalWorker.followClock(context, done)
    }
  }

  private companion object {
    // The periodic works that follow a set of the clock.
    const val FOLLOWING_WORKS = 2
  }
}

/** Writes the clock log, from the receiver and from the plugin. */
object ClockNotes {
  // Ten years, so the alarm that marks a running Vaultime never goes off.
  private val MARK_AFTER_MS = TimeUnit.DAYS.toMillis(3650)
  private const val MARK_ACTION = "org.vaultime.app.CLOCK_MARK"

  /**
   * Notes what the phone told, a line at most. Receivers and plugin
   * commands run on the main thread, so two notes never write at once. A
   * phone without a count of its starts notes nothing, and the core then
   * follows no clock. A note that fails, as on a full disk, removes the log,
   * so the core never follows the clock past a set the log missed, and the
   * next note begins it anew. Both are said in Android's log.
   */
  @Synchronized
  fun note(context: Context, heard: ClockLog.Heard) {
    val boot = try {
      UsageHistory.bootCount(context)
    } catch (error: Exception) {
      Log.w(LOG_TAG, "could not read the count of starts: ${error.message ?: error.javaClass.name}")
      null
    } ?: return
    val file = File(context.dataDir, ClockLog.FILE)
    try {
      val sinceBootMs = SystemClock.elapsedRealtime()
      val clock = PhoneClock(boot, System.currentTimeMillis() - sinceBootMs)
      val lines = if (file.isFile) ClockLog.parse(file.readText()) else emptyList()
      if (heard == ClockLog.Heard.BOOT && ClockLog.lookedFirst(lines, clock, sinceBootMs)) {
        ClockLog.markStart(file)
      } else {
        ClockLog.lineFor(heard, lines, clock, sinceBootMs, !marked(context))?.let { ClockLog.append(file, it) }
      }
    } catch (error: Exception) {
      val removed = file.delete() || !file.exists()
      Log.w(LOG_TAG, "could not note the clock, log removed: $removed: ${error.message ?: error.javaClass.name}")
    }
    try {
      mark(context)
    } catch (error: Exception) {
      Log.w(LOG_TAG, "could not mark a running Vaultime: ${error.message ?: error.javaClass.name}")
    }
  }

  private fun markIntent(context: Context, flags: Int): PendingIntent? =
    PendingIntent.getBroadcast(
      context,
      0,
      Intent(context, ClockReceiver::class.java).setAction(MARK_ACTION),
      flags or PendingIntent.FLAG_IMMUTABLE,
    )

  /**
   * Whether the mark of a running Vaultime is there. Force stopping drops
   * Vaultime's alarms, after which Android tells it of no set until it
   * opens again, and so does a restart, which begins a start of its own.
   */
  private fun marked(context: Context): Boolean = markIntent(context, PendingIntent.FLAG_NO_CREATE) != null

  /** Leaves the mark as an alarm far ahead, which holds it while Vaultime runs. */
  private fun mark(context: Context) {
    if (marked(context)) return
    val intent = markIntent(context, PendingIntent.FLAG_UPDATE_CURRENT) ?: return
    val alarms = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
    alarms.set(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + MARK_AFTER_MS, intent)
  }
}
