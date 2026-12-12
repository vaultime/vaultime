// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.os.Build
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.nio.ByteBuffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PicturesTest {
  /** The `ftyp` box of an ISO base media file, which states [size] or its own. */
  private fun ftyp(major: String, others: List<String>, size: Int = BRANDS_AT + BRAND_BYTES * others.size): ByteArray {
    val box = ByteArrayOutputStream()
    box.write(ByteBuffer.allocate(BRAND_BYTES).putInt(size).array())
    box.write("ftyp".toByteArray(Charsets.US_ASCII))
    box.write(major.toByteArray(Charsets.US_ASCII))
    box.write(ByteArray(BRAND_BYTES))
    others.forEach { box.write(it.toByteArray(Charsets.US_ASCII)) }
    return box.toByteArray()
  }

  /** A stream that hands out at most [step] bytes a read, as a provider may. */
  private fun trickle(bytes: ByteArray, step: Int) = object : InputStream() {
    private var at = 0

    override fun read(): Int = if (at < bytes.size) bytes[at++].toInt() and 0xFF else -1

    override fun read(target: ByteArray, offset: Int, length: Int): Int {
      if (at >= bytes.size) return -1
      val count = minOf(length, step, bytes.size - at)
      System.arraycopy(bytes, at, target, offset, count)
      at += count
      return count
    }
  }

  @Test
  fun cameraPhotoToldByBrands() {
    assertEquals(PhotoType.HEIF, Pictures.type(ftyp("heic", listOf("mif1", "heic"))))
    assertEquals(PhotoType.HEIF, Pictures.type(ftyp("mif1", listOf("heic"))))
    // An AVIF follows HEIF's image brand too.
    assertEquals(PhotoType.AVIF, Pictures.type(ftyp("avif", listOf("mif1", "miaf", "MA1B"))))
    assertEquals(PhotoType.AVIF, Pictures.type(ftyp("mif1", listOf("miaf", "avif"))))
  }

  @Test
  fun otherFilesStayAsTheyAre() {
    assertNull(Pictures.type(ftyp("isom", listOf("iso2", "avc1", "mp41"))))
    assertNull(Pictures.type(byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xE0.toByte())))
    assertNull(Pictures.type(ftyp("heic", emptyList()).copyOf(BRANDS_AT - 1)))
    assertNull(Pictures.type(ByteArray(0)))
  }

  @Test
  fun onlyBoxBrandsCount() {
    val heic = ftyp("heic", listOf("mif1"))
    assertEquals(PhotoType.HEIF, Pictures.type(heic + "avif".toByteArray(Charsets.US_ASCII)))
    // A size that runs to the end of the file, or follows in 64 bits, reads all that came.
    assertEquals(PhotoType.AVIF, Pictures.type(ftyp("mif1", listOf("avif"), size = 0)))
    assertEquals(PhotoType.AVIF, Pictures.type(ftyp("mif1", listOf("avif"), size = 1)))
  }

  @Test
  fun startReadWholeFromShortReads() {
    val bytes = ByteArray(BRANDS_AT * 2) { it.toByte() }
    assertArrayEquals(bytes.copyOf(BRANDS_AT), Pictures.head(trickle(bytes, 3), BRANDS_AT))
    assertArrayEquals(bytes, Pictures.head(ByteArrayInputStream(bytes)))
    assertTrue(Pictures.head(ByteArrayInputStream(ByteArray(0))).isEmpty())
  }

  @Test
  fun largePhotoScaledDown() {
    assertEquals(PixelSize(MAX_SIDE_PX, 1920), Pictures.fitted(4032, 3024, MAX_SIDE_PX))
    assertEquals(PixelSize(1920, MAX_SIDE_PX), Pictures.fitted(3024, 4032, MAX_SIDE_PX))
    assertEquals(PixelSize(MAX_SIDE_PX, MAX_SIDE_PX), Pictures.fitted(MAX_SIDE_PX, MAX_SIDE_PX, MAX_SIDE_PX))
    assertEquals(PixelSize(800, 600), Pictures.fitted(800, 600, MAX_SIDE_PX))
    assertEquals(PixelSize(MAX_SIDE_PX, 1), Pictures.fitted(100_000, 1, MAX_SIDE_PX))
  }

  @Test
  fun unreadablePhotoSaysWhatToDo() {
    val avifBeforeTwelve = Pictures.unreadable(PhotoType.AVIF, Build.VERSION_CODES.R)
    assertEquals("Android 11 and earlier cannot read AVIF pictures. Save it as PNG or JPEG and pick that.", avifBeforeTwelve)
    val damaged = Pictures.unreadable(PhotoType.AVIF, Build.VERSION_CODES.S)
    assertTrue(damaged.startsWith("Android could not read this picture"))
    assertEquals(damaged, Pictures.unreadable(PhotoType.HEIF, Build.VERSION_CODES.Q))
  }

  @Test
  fun tooLargePictureNamesLimit() {
    assertEquals("This picture is too large. Pick one under 64 MB.", Pictures.tooLarge(64L * 1024 * 1024))
  }

  private companion object {
    const val BRANDS_AT = 16
    const val BRAND_BYTES = 4
    const val MAX_SIDE_PX = 2560
  }
}
