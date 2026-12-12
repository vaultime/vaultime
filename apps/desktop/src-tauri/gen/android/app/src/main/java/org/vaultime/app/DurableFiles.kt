// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.channels.FileChannel
import java.nio.file.StandardOpenOption

/**
 * Writes that reached the disk when they return, as a sudden power off
 * must leave a file whole and a note never ahead of what it notes.
 */
object DurableFiles {
  /**
   * Appends [text] to [file], after a line break when a write cut short left
   * the last line without one, and syncs it and the folder that names it.
   */
  fun appendLines(file: File, text: String) {
    val lead = JournalLines.lead(file)
    FileOutputStream(file, true).use { out ->
      out.write((lead + text).toByteArray())
      out.fd.sync()
    }
    syncFolder(file.parentFile)
  }

  /** Writes [text] to [file] whole, synced and moved in place. */
  fun replaceWhole(file: File, text: String) {
    val passing = File(file.parentFile, "${file.name}.tmp")
    FileOutputStream(passing).use { out ->
      out.write(text.toByteArray())
      out.fd.sync()
    }
    if (!passing.renameTo(file)) {
      passing.delete()
      return
    }
    syncFolder(file.parentFile)
  }

  /** Syncs [folder], so a file made or moved there stays named after a power off. */
  private fun syncFolder(folder: File?) {
    folder ?: return
    try {
      FileChannel.open(folder.toPath(), StandardOpenOption.READ).use { it.force(true) }
    } catch (error: IOException) {
      // Android opens a folder this way. Elsewhere the file's own sync is all there is.
    }
  }
}
