// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.io.IOException
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class WaitingPlayTest {
  private val note = File(Files.createTempDirectory("journal").toFile(), WaitingPlay.FILE)

  @Test
  fun playWaitsUntilPassed() {
    assertNull(WaitingPlay.token(note))
    // The daily copy brought play, and the hourly copy after it none.
    WaitingPlay.note(note)
    val handed = WaitingPlay.token(note)
    assertNotNull(handed)
    WaitingPlay.passed(note, handed!!)
    assertNull(WaitingPlay.token(note))
  }

  @Test
  fun lostNoteStopsCopy() {
    // A folder in the note's place, which no rename replaces.
    note.mkdirs()
    File(note, "kept").writeText("")
    assertThrows(IOException::class.java) { WaitingPlay.note(note) }
  }

  @Test
  fun laterCopyKeepsNote() {
    WaitingPlay.note(note)
    val handed = WaitingPlay.token(note)!!
    // A copy while the pass ran, after the one it read up to.
    WaitingPlay.note(note)
    val later = WaitingPlay.token(note)
    assertNotEquals(handed, later)
    WaitingPlay.passed(note, handed)
    assertEquals(later, WaitingPlay.token(note))
  }
}
