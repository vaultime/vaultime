// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Test

class DurableFilesTest {
  private val dir = Files.createTempDirectory("durable").toFile()

  @Test
  fun appendsAfterCutLine() {
    val day = File(dir, "2026-12-12.jsonl")
    DurableFiles.appendLines(day, "{\"kind\":1}\n")
    // A copy cut short left half a line.
    day.appendText("{\"kind\":2,\"at_")
    DurableFiles.appendLines(day, "{\"kind\":3}\n")
    assertEquals("{\"kind\":1}\n{\"kind\":2,\"at_\n{\"kind\":3}\n", day.readText())
  }

  @Test
  fun replacesWholeWithoutLeftovers() {
    val note = File(dir, "copied-until")
    DurableFiles.replaceWhole(note, "1 old\n")
    DurableFiles.replaceWhole(note, "2 new\n")
    assertEquals("2 new\n", note.readText())
    assertEquals(listOf("copied-until"), dir.list()?.toList())
  }
}
