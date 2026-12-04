// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.fail
import org.junit.Test

class BoundedCopyTest {
  private val unread = object : InputStream() {
    override fun read(): Int {
      fail("read the document")
      return -1
    }
  }

  @Test
  fun aDocumentKnownToBeTooLargeIsNeitherReadNorCopied() {
    val refused = assertThrows(IOException::class.java) {
      BoundedCopy.copy(unread, MAX_BYTES + 1, MAX_BYTES) { fail("opened the copy"); ByteArrayOutputStream() }
    }
    assertEquals(BoundedCopy.TOO_LARGE, refused.message)
  }

  @Test
  fun aDocumentOfUnknownSizeStopsOnceMoreCame() {
    assertThrows(IOException::class.java) {
      BoundedCopy.copy(ByteArrayInputStream(ByteArray(MAX_BYTES.toInt() + 1)), null, MAX_BYTES) { ByteArrayOutputStream() }
    }
  }

  @Test
  fun aDocumentWithinTheSizeIsCopiedWhole() {
    val bytes = ByteArray(MAX_BYTES.toInt()) { it.toByte() }
    val copy = ByteArrayOutputStream()
    BoundedCopy.copy(ByteArrayInputStream(bytes), MAX_BYTES, MAX_BYTES) { copy }
    assertArrayEquals(bytes, copy.toByteArray())
  }

  private companion object {
    const val MAX_BYTES = 64L
  }
}
