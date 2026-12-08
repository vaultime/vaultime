// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.io.FileOutputStream
import kotlin.math.abs

/**
 * The phone's clock log, `clock-log` in the data folder: a line each time
 * the phone started, its clock was set or Vaultime found it changed, with
 * Android's count of the phone's starts, when the phone started by its
 * clock and the time since that start. Android moves its whole usage
 * history by every set of the clock but not by a restart, so the core
 * follows a set across restarts with it. It decides nothing about play.
 */
object ClockLog {
  // The file and the names of the lines, the same as USAGE_CLOCK_LOG_FILE
  // and `Noted` in the core, which a test of the core checks.
  const val FILE = "clock-log"
  const val START = "start"
  const val SET = "set"
  const val SEEN = "seen"
  const val STOPPED = "stopped"

  // The mark each line ends with, the same as USAGE_CLOCK_LOG_LINE_END in the
  // core, which a test checks, so a line a write cut short never reads.
  const val LINE_END = "."

  // The furthest from 1970 either way a clock of the log may lie, the start
  // of the year 3000, and the longest time since a start, the same as
  // USAGE_CLOCK_LIMIT_MS in the core, which a test checks, so no sum of them
  // leaves the times a date holds.
  const val CLOCK_LIMIT_MS = 32_503_680_000_000L

  // Lines kept at most, years of starts, after which the oldest starts go.
  private const val MAX_LINES = 2000

  /** What the phone told. */
  enum class Heard {
    /** It started. */
    BOOT,

    /** Its clock was set. */
    TIME_SET,

    /** Vaultime opened or reads the usage history and looks at the clock. */
    LOOK,
  }

  /** One line: what noted it, in which start, with which clock, how long after the start. */
  data class Line(val kind: String, val boot: Long, val startedMs: Long, val sinceBootMs: Long) {
    override fun toString() = "$kind $boot $startedMs $sinceBootMs $LINE_END"
  }

  /**
   * The lines of [text] in order, null for one that does not read: without
   * its end mark, with a negative count of starts or time since a start, or
   * with a clock or a time since the start past [CLOCK_LIMIT_MS].
   */
  fun parse(text: String): List<Line?> = linesOf(text).map(::parseLine)

  /** The lines of [text] as the core splits them too: at each line feed, empty ones left out. */
  private fun linesOf(text: String): List<String> = text.split('\n').filter { it.isNotEmpty() }

  /** The parts of [line] as the core splits them too: at each space. */
  private fun partsOf(line: String): List<String> = line.split(' ')

  /** A number as the core reads one: ASCII digits with an optional sign, as Kotlin takes other scripts' digits too. */
  private val NUMBER = Regex("[+-]?[0-9]+")

  private fun parseLine(line: String): Line? {
    val parts = partsOf(line)
    if (parts.size != 5 || parts[0] !in setOf(START, SET, SEEN, STOPPED) || parts[4] != LINE_END) return null
    val (boot, startedMs, sinceBootMs) = parts.subList(1, 4).map { (if (NUMBER.matches(it)) it.toLongOrNull() else null) ?: return null }
    if (boot < 0 || sinceBootMs !in 0..CLOCK_LIMIT_MS || startedMs !in -CLOCK_LIMIT_MS..CLOCK_LIMIT_MS) return null
    return Line(parts[0], boot, startedMs, sinceBootMs)
  }

  /**
   * The line to note when the phone told [heard] with its [clock], [sinceBootMs]
   * after its start, after [lines], null when the log holds it already.
   * [stopped] says Vaultime was stopped since its last line, so it heard no
   * set since. A start notes the clock Android counts in from then, also
   * where the log has lines of the same count from before, as a phone that
   * did not count a start leaves, which the core then trusts no place of.
   * Only a start heard after Vaultime noted this very start, by its clock
   * and an earlier time since it, notes none, see [lookedFirst]. A look notes a clock that
   * changed by more than Android leaves alone since the last line of the
   * start, at a moment the log cannot tell, and the first clock of a start
   * the log has no line of. After a line that does not read only the lines
   * after it count, as the core reads them.
   */
  fun lineFor(heard: Heard, lines: List<Line?>, clock: PhoneClock, sinceBootMs: Long, stopped: Boolean): Line? {
    val ofBoot = lines.takeLastWhile { it != null }.filterNotNull().filter { it.boot == clock.boot }
    val last = ofBoot.lastOrNull()
    val thisStart = last != null &&
      abs(clock.startedMs - last.startedMs) <= PhoneClock.CLOCK_SET_MS &&
      last.sinceBootMs <= sinceBootMs
    val kind = when {
      heard == Heard.BOOT && !thisStart -> START
      last == null -> if (heard == Heard.TIME_SET) SET else SEEN
      stopped -> STOPPED
      heard == Heard.TIME_SET -> SET
      abs(clock.startedMs - last.startedMs) > PhoneClock.CLOCK_SET_MS -> SEEN
      else -> return null
    }
    return Line(kind, clock.boot, clock.startedMs, sinceBootMs)
  }

  /**
   * Whether a start told with its [clock], [sinceBootMs] after it, finds
   * one line of the start in [lines], the last, a look of the same clock
   * from before, as when Vaultime opened before Android told it of the
   * start. That line then reads as the start's, see [markStart], so the
   * core follows the clock across the restart.
   */
  fun lookedFirst(lines: List<Line?>, clock: PhoneClock, sinceBootMs: Long): Boolean {
    val ofBoot = lines.takeLastWhile { it != null }.filterNotNull().filter { it.boot == clock.boot }
    val only = ofBoot.singleOrNull() ?: return false
    return only == lines.lastOrNull() &&
      only.kind == SEEN &&
      abs(clock.startedMs - only.startedMs) <= PhoneClock.CLOCK_SET_MS &&
      only.sinceBootMs <= sinceBootMs
  }

  /**
   * Makes the last line of [file], a look that [lookedFirst] found, the
   * start's line, moved in place whole.
   */
  fun markStart(file: File) {
    val lines = linesOf(file.readText())
    val look = lines.lastOrNull()?.let(::parseLine)?.takeIf { it.kind == SEEN } ?: return
    replaceWhole(file, lines.dropLast(1) + look.copy(kind = START).toString())
  }

  /**
   * How far Android moved what it recorded while the clock was [earlier],
   * with the phone's clock [now], as the core's `PhoneClock::moved_since`
   * tells it: the change of the clock within one start, and across restarts
   * from [lines], the change in [earlier]'s start up to its end and in each
   * later start from its beginning. Null where the lines do not follow every
   * start since from its beginning, or a start's clock began before the
   * last line of the start before, as when its chip lost power, and where
   * [earlier] may have run in another start under its count than the
   * newest, see [inNewestStart].
   */
  fun movedSince(lines: List<Line?>, now: PhoneClock, earlier: PhoneClock): Long? {
    val read = lines.takeLastWhile { it != null }.filterNotNull()
    if (!inNewestStart(read, earlier)) return null
    if (now.boot == earlier.boot) return now.startedMs - earlier.startedMs
    if (now.boot < earlier.boot) return null
    val byBoot = read.groupBy { it.boot }.mapValues { startsIn(it.value) }
    var moved = 0L
    var last = now.startedMs
    for (boot in now.boot downTo earlier.boot + 1) {
      // A count that holds two starts hides how they followed one another.
      val starts = byBoot[boot]?.takeIf { it.size == 1 } ?: return null
      val first = starts.last().first()
      val before = byBoot[boot - 1]?.last()?.last() ?: return null
      if (first.kind != START || first.startedMs < before.startedMs + before.sinceBootMs) return null
      moved += last - first.startedMs
      last = before.startedMs
    }
    return moved + last - earlier.startedMs
  }

  /**
   * The lines of one count of starts, in the order written, split into the
   * starts they hold as the core's `Started::of` splits them: anew at each
   * start line after the first line and where the time since the start
   * goes back, as a phone that did not count a start leaves.
   */
  private fun startsIn(lines: List<Line>): List<List<Line>> {
    val starts = mutableListOf<MutableList<Line>>()
    for (line in lines) {
      val start = starts.lastOrNull()
      if (start != null && line.kind != START && line.sinceBootMs >= start.last().sinceBootMs) {
        start.add(line)
      } else {
        starts.add(mutableListOf(line))
      }
    }
    return starts
  }

  /**
   * Whether [clock] ran in the newest start under its count, as the core's
   * `ClockLog::in_newest_start` tells it: always where the count holds one
   * start, else only where a line of its newest start notes that clock,
   * give or take a change Android leaves alone, and no line of an earlier
   * one does.
   */
  private fun inNewestStart(lines: List<Line>, clock: PhoneClock): Boolean {
    val starts = startsIn(lines.filter { it.boot == clock.boot })
    if (starts.size <= 1) return true
    val notes = { line: Line -> abs(line.startedMs - clock.startedMs) <= PhoneClock.CLOCK_SET_MS }
    return starts.last().any(notes) && starts.dropLast(1).flatten().none(notes)
  }

  /** The same, nothing for a change Android leaves alone, as `PhoneClock::set_since`. */
  fun setSince(lines: List<Line?>, now: PhoneClock, earlier: PhoneClock): Long? =
    movedSince(lines, now, earlier)?.let { if (abs(it) > PhoneClock.CLOCK_SET_MS) it else 0L }

  /**
   * [lines] as kept once they grow past [MAX_LINES]: the newest starts that
   * fit in half of it, each start whole, so the core never finds a start
   * without its first line. The newest start stays whole however long it
   * grew.
   */
  fun kept(lines: List<String>): List<String> {
    if (lines.size <= MAX_LINES) return lines
    var from = lines.size - MAX_LINES / 2
    val bootOf = { line: String -> partsOf(line).getOrNull(1) }
    val sameStart = { at: Int -> bootOf(lines[at]) == bootOf(lines[at - 1]) }
    while (from in 1 until lines.size && sameStart(from)) from++
    if (from >= lines.size) {
      from = lines.size - 1
      while (from > 0 && sameStart(from)) from--
    }
    return lines.drop(from)
  }

  /**
   * Appends [line] to [file], after a line break when a write cut short left
   * the last line without one, and waits until it reached the disk, as a
   * set lost to a sudden power off would leave the log wrong without a sign.
   * A log grown too long is cut to [kept] and moved in place whole.
   */
  fun append(file: File, line: Line) {
    FileOutputStream(file, true).use { out ->
      out.write((JournalLines.lead(file) + line + "\n").toByteArray())
      out.fd.sync()
    }
    val lines = linesOf(file.readText())
    val kept = kept(lines)
    if (kept.size == lines.size) return
    replaceWhole(file, kept)
  }

  /** Writes [lines] to [file] whole, synced and moved in place. */
  private fun replaceWhole(file: File, lines: List<String>) {
    val passing = File(file.parentFile, "$FILE.tmp")
    FileOutputStream(passing).use { out ->
      out.write(lines.joinToString(separator = "\n", postfix = "\n").toByteArray())
      out.fd.sync()
    }
    if (!passing.renameTo(file)) passing.delete()
  }
}
