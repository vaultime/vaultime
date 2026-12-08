// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.io.RandomAccessFile

/** The lines of a day of the usage journal, which copies append to. */
object JournalLines {
  /**
   * What goes before lines appended to [day]: a line break when a copy cut
   * short left its last line without one, so the next line does not run
   * into it and get lost with it.
   */
  fun lead(day: File): String {
    if (!day.isFile || day.length() == 0L) return ""
    val last = RandomAccessFile(day, "r").use { file ->
      file.seek(file.length() - 1)
      file.read()
    }
    return if (last == '\n'.code) "" else "\n"
  }
}
