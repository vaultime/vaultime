// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

/** Which addresses Android's file picker may hand Vaultime as a document. */
object PickedDocuments {
  /** What a document from anywhere else says. */
  const val REFUSED = "Vaultime opens and saves only documents picked in Android's file picker. Pick the file there again."

  private const val CONTENT_SCHEME = "content"

  /**
   * Whether an address of [scheme] and [authority] is a document another
   * app's provider hands over, never a `file://` path or one of Vaultime's
   * own providers, as of the package [own], so no file of Vaultime's own
   * goes in or out as a picked one.
   */
  fun accepts(scheme: String?, authority: String?, own: String): Boolean =
    scheme == CONTENT_SCHEME &&
      !authority.isNullOrEmpty() &&
      authority != own &&
      !authority.startsWith("$own.")
}
