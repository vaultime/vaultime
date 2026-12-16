// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import java.io.File
import java.time.LocalDate
import java.util.concurrent.TimeUnit

/**
 * Copies the usage history of the phone games since its last copy into the
 * usage journal, as Android keeps it only about ten days. The daily worker
 * and the pass in the background run it, one at a time, and whichever
 * copied play leaves a note that a pass is owed, see [WaitingPlay]. It
 * decides nothing about play: the core reads the journal like the history
 * itself.
 */
object JournalCopy {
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
  // The field of a line that names its app, as UsageHistory writes it.
  private const val PACKAGE = "package"

  /**
   * What a copy left: up to when the journal holds every event, and the
   * token of the newest copy whose play of the games waits for a pass, this
   * one's or an earlier one's, null while none does, see [WaitingPlay].
   */
  class Copied(val untilMs: Long, val waiting: String?)

  /**
   * Copies what Android recorded of the games since the last copy, up to
   * now, and notes that its play waits for a pass where it brought any.
   * Null without usage access or games, when there is nothing to copy.
   */
  @Synchronized
  fun copy(context: Context): Copied? {
    val dir = File(context.dataDir, JOURNAL_DIR)
    val waits = File(dir, WaitingPlay.FILE)
    val packagesFile = File(dir, PACKAGES_FILE)
    if (!UsageHistory.hasAccess(context) || !packagesFile.isFile) {
      return null
    }
    val packages = packagesFile.readLines().map { it.trim() }.filter { it.isNotEmpty() }.toSet()
    if (packages.isEmpty()) {
      return null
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
    // Noted before the copy's end moves past the play, so a power off never
    // leaves play no pass is asked for.
    if (events.any { it.optString(PACKAGE) in packages }) {
      WaitingPlay.note(waits)
    }
    DurableFiles.replaceWhole(copiedFile, CopiedUntil.line(now, start.clock))
    return Copied(now, WaitingPlay.token(waits))
  }

  /**
   * Notes that a pass handed on the play of the copy that left [token], one
   * at a time with the copies, so a copy meanwhile keeps its own note.
   */
  @Synchronized
  fun passed(context: Context, token: String) {
    WaitingPlay.passed(File(File(context.dataDir, JOURNAL_DIR), WaitingPlay.FILE), token)
  }
}
