// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.File
import java.io.IOException
import java.util.UUID

/**
 * Whether play that a copy of the usage journal brought still waits to be
 * handed on by a pass in the background, kept as a note in the journal. The
 * daily copy brings play too, and a pass may find another one running, no
 * server or nobody at home, while only a pass reads play and sends it, so
 * the note outlives the copy and the hourly pass runs while it is there. It
 * holds a token of the newest copy that brought play, so a pass clears only
 * the note it was handed, never that of a copy that came while it ran.
 */
object WaitingPlay {
  // The note's file in the usage journal, which the core never reads.
  const val FILE = "play-waits"

  /**
   * Notes in [file] that a copy brought play, with a new token in place of
   * any earlier one. Throws when the note did not take, as on a full disk,
   * so the copy stops before its end moves past the play and the next one
   * copies it again.
   */
  fun note(file: File) {
    val token = UUID.randomUUID().toString()
    DurableFiles.replaceWhole(file, token)
    if (token(file) != token) {
      throw IOException("the note that play waits for a pass did not take")
    }
  }

  /** The token of the newest copy whose play waits, null while none does. */
  fun token(file: File): String? = file.takeIf { it.isFile }?.readText()?.trim()?.takeIf { it.isNotEmpty() }

  /** Clears the note of [file] once a pass handed on the play of the copy that left [token], unless a later copy brought play since. */
  fun passed(file: File, token: String) {
    if (token(file) == token) {
      file.delete()
    }
  }
}
