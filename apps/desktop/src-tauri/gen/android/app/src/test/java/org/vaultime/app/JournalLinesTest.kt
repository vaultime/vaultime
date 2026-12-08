// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Test

class JournalLinesTest {
  private fun day(text: String?): File {
    val dir = Files.createTempDirectory("journal").toFile()
    val day = File(dir, "2026-11-30.jsonl")
    text?.let { day.writeText(it) }
    return day
  }

  @Test
  fun wholeDayNeedsNoBreak() {
    assertEquals("", JournalLines.lead(day(null)))
    assertEquals("", JournalLines.lead(day("")))
    assertEquals("", JournalLines.lead(day("{\"kind\":1}\n")))
  }

  @Test
  fun cutLineGetsBreakFirst() {
    assertEquals("\n", JournalLines.lead(day("{\"kind\":1}\n{\"kind\":2,\"at_")))
  }
}
