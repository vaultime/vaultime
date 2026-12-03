// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/** A copy of a picked document that stops at a size. */
object BoundedCopy {
  const val TOO_LARGE = "The file you picked is too large to be a Vaultime backup."

  /**
   * Copies [input] into what [output] opens. Refuses before it opens or
   * reads anything when [knownSize], the size the document's provider
   * names, is past [maxBytes], and otherwise as soon as more came.
   */
  fun copy(input: InputStream, knownSize: Long?, maxBytes: Long, output: () -> OutputStream) {
    if (knownSize != null && knownSize > maxBytes) throw IOException(TOO_LARGE)
    output().use { target ->
      val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
      var copied = 0L
      while (true) {
        val read = input.read(buffer)
        if (read < 0) break
        copied += read
        if (copied > maxBytes) throw IOException(TOO_LARGE)
        target.write(buffer, 0, read)
      }
    }
  }
}
