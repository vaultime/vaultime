// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ClockLogTest {
  private val clock = PhoneClock(BOOT, STARTED)
  private val started = ClockLog.Line(ClockLog.START, BOOT, STARTED, 20_000)

  private fun note(heard: ClockLog.Heard, lines: List<ClockLog.Line?>, now: PhoneClock = clock, stopped: Boolean = false) =
    ClockLog.lineFor(heard, lines, now, SINCE, stopped)

  private fun set(by: Long) = clock.copy(startedMs = clock.startedMs + by)

  private fun line(kind: String, boot: Long, startedMs: Long) = ClockLog.Line(kind, boot, startedMs, SINCE)

  @Test
  fun followsSetsAcrossRestarts() {
    // A day ahead in one start, an hour back in the next.
    val lines = listOf(
      line(ClockLog.START, BOOT, STARTED),
      line(ClockLog.SET, BOOT, STARTED + DAY),
      line(ClockLog.START, BOOT + 1, STARTED + 2 * DAY),
      line(ClockLog.SET, BOOT + 1, STARTED + 2 * DAY - HOUR),
    )
    val now = PhoneClock(BOOT + 1, STARTED + 2 * DAY - HOUR)
    assertEquals(DAY - HOUR, ClockLog.movedSince(lines, now, clock))
    assertEquals(-HOUR, ClockLog.movedSince(lines, now, PhoneClock(BOOT, STARTED + DAY)))
    val drifted = PhoneClock(BOOT + 1, STARTED + 2 * DAY + 1_500)
    assertEquals("a change Android leaves alone", 0L, ClockLog.setSince(lines, drifted, PhoneClock(BOOT + 1, STARTED + 2 * DAY)))
    // Automatic time right after a start breaks nothing.
    val timed = listOf(line(ClockLog.START, BOOT, STARTED), line(ClockLog.START, BOOT + 1, STARTED + DAY), line(ClockLog.SET, BOOT + 1, STARTED + DAY + 400))
    assertEquals(400L, ClockLog.movedSince(timed, PhoneClock(BOOT + 1, STARTED + DAY + 400), clock))
  }

  @Test
  fun uncountedStartBreaksFollow() {
    // Started again an hour later without counting it.
    val twice = listOf(line(ClockLog.START, BOOT, STARTED), line(ClockLog.START, BOOT, STARTED + HOUR))
    val now = PhoneClock(BOOT, STARTED + HOUR)
    assertNull(ClockLog.movedSince(twice, now, clock))
    assertEquals(DAY, ClockLog.movedSince(twice, PhoneClock(BOOT, STARTED + HOUR + DAY), now))
    // Its time since the start going back says the same.
    val back = listOf(line(ClockLog.START, BOOT, STARTED), ClockLog.Line(ClockLog.SEEN, BOOT, STARTED + HOUR, SINCE - 1))
    assertNull(ClockLog.movedSince(back, now, clock))
    // A later count follows only its newest start, and nothing before it.
    val counted = listOf(line(ClockLog.START, BOOT - 1, STARTED - DAY)) + twice + line(ClockLog.START, BOOT + 1, STARTED + 2 * DAY)
    val next = PhoneClock(BOOT + 1, STARTED + 2 * DAY)
    assertEquals(0L, ClockLog.movedSince(counted, next, now))
    assertNull(ClockLog.movedSince(counted, next, clock))
    assertNull(ClockLog.movedSince(counted, next, PhoneClock(BOOT - 1, STARTED - DAY)))
  }

  @Test
  fun gapTellsNothing() {
    val now = PhoneClock(BOOT + 1, STARTED + DAY)
    val missed = listOf(line(ClockLog.START, BOOT, STARTED), line(ClockLog.SEEN, BOOT + 1, STARTED + DAY))
    assertNull("a start the log missed", ClockLog.movedSince(missed, now, clock))
    val behind = listOf(line(ClockLog.START, BOOT, STARTED), line(ClockLog.START, BOOT + 1, STARTED - DAY), line(ClockLog.SET, BOOT + 1, STARTED + DAY))
    assertNull("a clock that went back across the restart", ClockLog.movedSince(behind, now, clock))
    val broken = listOf(line(ClockLog.START, BOOT, STARTED), null, line(ClockLog.START, BOOT + 1, STARTED + DAY))
    assertNull("a broken line", ClockLog.movedSince(broken, now, clock))
    assertNull("a later start", ClockLog.movedSince(missed, clock, now))
  }

  @Test
  fun bootNotesStart() {
    assertEquals(ClockLog.Line(ClockLog.START, BOOT, STARTED, SINCE), note(ClockLog.Heard.BOOT, emptyList()))
    // A restart begins a start of its own, whatever the last one noted.
    val before = ClockLog.Line(ClockLog.SET, BOOT - 1, STARTED - HOUR, 9_000)
    assertEquals(ClockLog.START, note(ClockLog.Heard.BOOT, listOf(before), stopped = true)?.kind)
  }

  @Test
  fun setNotesSet() {
    assertEquals(ClockLog.Line(ClockLog.SET, BOOT, STARTED + DAY, SINCE), note(ClockLog.Heard.TIME_SET, listOf(started), set(DAY)))
    // Before the start of its boot, so the log cannot tell what Android counted in before.
    assertEquals(ClockLog.SET, note(ClockLog.Heard.TIME_SET, emptyList(), set(DAY))?.kind)
  }

  @Test
  fun lookNotesOnlyWhatChanged() {
    assertNull(note(ClockLog.Heard.LOOK, listOf(started)))
    assertNull("a change Android leaves alone", note(ClockLog.Heard.LOOK, listOf(started), set(1_500)))
    assertEquals(ClockLog.SEEN, note(ClockLog.Heard.LOOK, listOf(started), set(HOUR))?.kind)
    assertEquals("a start the log missed", ClockLog.SEEN, note(ClockLog.Heard.LOOK, emptyList())?.kind)
    // A start heard after Vaultime looked in that start notes none, and
    // the look reads as the start's line.
    val seen = ClockLog.Line(ClockLog.SEEN, BOOT, STARTED, 5_000)
    assertNull(note(ClockLog.Heard.BOOT, listOf(seen)))
    assertTrue(ClockLog.lookedFirst(listOf(started.copy(boot = BOOT - 1), seen), clock, SINCE))
    assertFalse("another clock", ClockLog.lookedFirst(listOf(seen), set(HOUR), SINCE))
    assertFalse("a set after it", ClockLog.lookedFirst(listOf(seen, seen.copy(kind = ClockLog.SET)), clock, SINCE))
    assertFalse("a start line", ClockLog.lookedFirst(listOf(started), clock, SINCE))
  }

  @Test
  fun lookBeforeStartReadsAsStart() {
    val file = File(Files.createTempDirectory("clock").toFile(), ClockLog.FILE)
    val earlier = started.copy(boot = BOOT - 1)
    val seen = ClockLog.Line(ClockLog.SEEN, BOOT, STARTED, 5_000)
    file.writeText("$earlier\n$seen\n")
    ClockLog.markStart(file)
    assertEquals("$earlier\n${seen.copy(kind = ClockLog.START)}\n", file.readText())
  }

  @Test
  fun startUnderSameCountNotesStart() {
    // The phone started again an hour later and did not count it.
    assertEquals(ClockLog.START, note(ClockLog.Heard.BOOT, listOf(started), set(HOUR))?.kind)
    // Its time since the start went back, by the same clock.
    val later = ClockLog.Line(ClockLog.SEEN, BOOT, STARTED, DAY)
    assertEquals(ClockLog.START, note(ClockLog.Heard.BOOT, listOf(started, later))?.kind)
  }

  @Test
  fun stopNotesStopped() {
    assertEquals(ClockLog.STOPPED, note(ClockLog.Heard.LOOK, listOf(started), stopped = true)?.kind)
    assertEquals(ClockLog.STOPPED, note(ClockLog.Heard.TIME_SET, listOf(started), set(DAY), stopped = true)?.kind)
  }

  @Test
  fun brokenLineStartsOver() {
    val lines = ClockLog.parse("start $BOOT $STARTED 20000 .\nset $BOOT 12\nnot a line\n")
    assertEquals(listOf(started, null, null), lines)
    assertEquals(ClockLog.SEEN, note(ClockLog.Heard.LOOK, lines)?.kind)
  }

  @Test
  fun parsesWhatItWrites() {
    val line = ClockLog.Line(ClockLog.SET, BOOT, -5, 7)
    assertEquals("set $BOOT -5 7 .", line.toString())
    assertEquals(listOf(line), ClockLog.parse("$line\n\n"))
    assertEquals(listOf(null), ClockLog.parse("later $BOOT 1 2 ."))
    assertEquals("cut in its last number", listOf(null), ClockLog.parse("set $BOOT -5 7"))
    assertEquals(listOf(null, null), ClockLog.parse("set -1 5 7 .\nset $BOOT 5 -7 ."))
    val far = ClockLog.CLOCK_LIMIT_MS + 1
    assertEquals("past the limit", listOf(null, null), ClockLog.parse("set $BOOT -$far 7 .\nset $BOOT 5 $far ."))
    assertEquals("split as the core splits", listOf(null, null), ClockLog.parse("set $BOOT  5 7 .\nset $BOOT 5 7 .\r\n"))
    assertEquals("digits of another script", listOf(null), ClockLog.parse("set $BOOT \u0665 7 ."))
    assertEquals(listOf(ClockLog.Line(ClockLog.SET, BOOT, 5, 7)), ClockLog.parse("set $BOOT +5 7 ."))
  }

  @Test
  fun appendsAfterCutLine() {
    val file = File(Files.createTempDirectory("clock").toFile(), ClockLog.FILE)
    file.writeText("start $BOOT $STARTED 2")
    ClockLog.append(file, started)
    assertEquals("start $BOOT $STARTED 2\n$started\n", file.readText())
  }

  @Test
  fun longLogKeepsWholeStarts() {
    val lines = (0 until 2001).map { "set ${it / 3} 0 $it" }
    val kept = ClockLog.kept(lines)
    assertEquals(lines.takeLast(kept.size), kept)
    assertEquals("set 334 0 1002", kept.first())
    assertEquals(lines.take(2000), ClockLog.kept(lines.take(2000)))
    // A start longer than half the log stays whole.
    val long = (0 until 2001).map { "set ${if (it < 10) 1 else 2} 0 $it" }
    assertEquals(long.drop(10), ClockLog.kept(long))
  }

  private companion object {
    const val BOOT = 12L
    const val STARTED = 1_796_000_000_000L
    const val SINCE = 60_000L
    const val HOUR = 3_600_000L
    const val DAY = 24 * HOUR
  }
}
