// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

/** How a picture the player picks is checked as Android copies it for the core. */
object Pictures {
  /** Bytes in a megabyte, as the core counts them in its messages. */
  private const val BYTES_PER_MEGABYTE = 1024L * 1024L

  /** What a picture past [maxBytes] says, as the core says it of a background. */
  fun tooLarge(maxBytes: Long): String = "This picture is too large. Pick one under ${maxBytes / BYTES_PER_MEGABYTE} MB."
}
