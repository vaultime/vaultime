// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import org.junit.Assert.assertEquals
import org.junit.Test

class PicturesTest {
  @Test
  fun tooLargePictureNamesLimit() {
    assertEquals("This picture is too large. Pick one under 64 MB.", Pictures.tooLarge(64L * 1024 * 1024))
  }
}
