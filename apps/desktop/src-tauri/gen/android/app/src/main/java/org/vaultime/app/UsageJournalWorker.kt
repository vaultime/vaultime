// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import java.io.File
import java.time.LocalDate
import java.util.concurrent.TimeUnit

/**
 * Copies the usage history of the phone games since its last copy into the
 * usage journal once a day, as Android keeps it only about ten days. It
 * decides nothing: the core reads the journal like the history itself.
 */
class UsageJournalWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
  override fun doWork(): Result {
    val context = applicationContext
    val dir = File(context.dataDir, JOURNAL_DIR)
    val packagesFile = File(dir, PACKAGES_FILE)
    if (!UsageHistory.hasAccess(context) || !packagesFile.isFile) {
      return Result.success()
    }
    val packages = packagesFile.readLines().map { it.trim() }.filter { it.isNotEmpty() }.toSet()
    if (packages.isEmpty()) {
      return Result.success()
    }
    val now = System.currentTimeMillis()
    val clock = UsageHistory.clock(context, now)
    // From where the last copy ended, as Android may hold a run back for
    // days, moved as Android moved its history since, also across restarts
    // the clock log follows.
    val copiedFile = File(dir, COPIED_UNTIL_FILE)
    val oldest = now - TimeUnit.DAYS.toMillis(KEPT_DAYS)
    val clockLog = File(context.dataDir, ClockLog.FILE).takeIf { it.isFile }?.readText()
    val start = CopiedUntil.start(
      copiedFile.takeIf { it.isFile }?.readText(),
      clock,
      now,
      oldest,
      clockLog?.let(ClockLog::parse).orEmpty(),
    )
    val events = UsageHistory.read(context, start.fromMs, now, packages)
    if (events.isNotEmpty()) {
      val day = File(dir, "${LocalDate.now()}.$JOURNAL_EXTENSION")
      // Each line notes the clock it was copied in, so the core finds it
      // where Android moved the history since.
      start.clock?.let { copiedIn -> events.forEach { CopiedUntil.note(it, copiedIn) } }
      val lines = events.joinToString(separator = "\n", postfix = "\n") { it.toString() }
      // On the disk before the note of where the copy ended moves past
      // them, so a power off never loses lines the next copy skips.
      DurableFiles.appendLines(day, lines)
    }
    DurableFiles.replaceWhole(copiedFile, CopiedUntil.line(now, start.clock))
    return Result.success()
  }

  companion object {
    // The same as USAGE_JOURNAL_DIR, USAGE_JOURNAL_EXTENSION and
    // USAGE_PACKAGES_FILE in the core's constants.rs, which a test checks.
    const val JOURNAL_DIR = "usage-journal"
    const val JOURNAL_EXTENSION = "jsonl"
    const val PACKAGES_FILE = "packages"

    // Where the last copy ended, in milliseconds since 1970, with the clock
    // it counted in. The core reads an event that two copies hold once.
    private const val COPIED_UNTIL_FILE = "copied-until"
    // How far back Android keeps the usage history, as USAGE_FIRST_READ_MS
    // in the core's constants.rs.
    private const val KEPT_DAYS = 10L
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
