// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PickedDocumentsTest {
  private val own = "org.vaultime.app"

  @Test
  fun takesOtherProviders() {
    assertTrue(PickedDocuments.accepts("content", "com.android.providers.downloads.documents", own))
  }

  @Test
  fun refusesFilePaths() {
    assertFalse(PickedDocuments.accepts("file", null, own))
    assertFalse(PickedDocuments.accepts("file", "", own))
    assertFalse(PickedDocuments.accepts(null, null, own))
  }

  @Test
  fun refusesOwnProviders() {
    assertFalse(PickedDocuments.accepts("content", own, own))
    assertFalse(PickedDocuments.accepts("content", "$own.androidx-startup", own))
    // Another app whose name only starts like it is not Vaultime's.
    assertTrue(PickedDocuments.accepts("content", "${own}er.files", own))
  }
}
