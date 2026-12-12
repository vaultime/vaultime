// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.os.Build
import java.io.InputStream
import java.nio.ByteBuffer
import kotlin.math.roundToInt

/** PNG ignores the quality, which Android still asks for. */
internal const val PNG_QUALITY = 100

/** A photo type of phone cameras that the core cannot read, which Android turns into PNG for it. */
enum class PhotoType { HEIF, AVIF }

/** A size in pixels. */
data class PixelSize(val width: Int, val height: Int)

/** How a picture the player picks is told apart and sized as Android turns it into PNG. */
object Pictures {
  /** Bytes read from the start of a file to tell its type, room for the brands of its `ftyp` box. */
  const val HEAD_BYTES = 256

  /** Bytes in a megabyte, as the core counts them in its messages. */
  private const val BYTES_PER_MEGABYTE = 1024L * 1024L

  // An ISO base media file starts with its `ftyp` box: the box's size and
  // type, the main brand, its version, then the other brands it follows.
  private const val BOX_TYPE = "ftyp"
  private const val BOX_TYPE_AT = 4
  private const val MAJOR_BRAND_AT = 8
  private const val OTHER_BRANDS_AT = 16
  private const val BRAND_BYTES = 4
  private const val UINT_MASK = 0xFFFFFFFFL

  private val AVIF_BRANDS = setOf("avif", "avis")
  private val HEIF_BRANDS = setOf("heic", "heix", "heim", "heis", "hevc", "hevx", "hevm", "hevs", "mif1", "msf1")

  /** The first [max] bytes of [input], or all of it when it is shorter. */
  fun head(input: InputStream, max: Int = HEAD_BYTES): ByteArray {
    val bytes = ByteArray(max)
    var read = 0
    while (read < max) {
      val count = input.read(bytes, read, max - read)
      if (count < 0) break
      read += count
    }
    return bytes.copyOf(read)
  }

  /**
   * The photo type the brands of the `ftyp` box in [head], the start of a
   * file, name, or null for any other file. An AVIF names a brand of HEIF
   * too, so its own brand wins.
   */
  fun type(head: ByteArray): PhotoType? {
    if (head.size < OTHER_BRANDS_AT || brand(head, BOX_TYPE_AT) != BOX_TYPE) return null
    val boxBytes = ByteBuffer.wrap(head, 0, BRAND_BYTES).int.toLong() and UINT_MASK
    // A size that runs to the end of the file or follows in 64 bits reads
    // all that came, which holds the brands after the longer size too.
    val end = if (boxBytes >= OTHER_BRANDS_AT && boxBytes <= head.size) boxBytes.toInt() else head.size
    val brands = (OTHER_BRANDS_AT..end - BRAND_BYTES step BRAND_BYTES).map { brand(head, it) } + brand(head, MAJOR_BRAND_AT)
    return when {
      brands.any { it in AVIF_BRANDS } -> PhotoType.AVIF
      brands.any { it in HEIF_BRANDS } -> PhotoType.HEIF
      else -> null
    }
  }

  private fun brand(head: ByteArray, at: Int): String = String(head, at, BRAND_BYTES, Charsets.US_ASCII)

  /**
   * The size a picture of [width] by [height] pixels decodes to: its own
   * when no side is longer than [maxSidePx], else scaled down to that, at
   * least a pixel each way.
   */
  fun fitted(width: Int, height: Int, maxSidePx: Int): PixelSize {
    val longest = maxOf(width, height)
    if (longest <= maxSidePx) return PixelSize(width, height)
    val scale = maxSidePx.toDouble() / longest
    return PixelSize(maxOf(1, (width * scale).roundToInt()), maxOf(1, (height * scale).roundToInt()))
  }

  /** What a picture past [maxBytes] says, as the core says it of a background. */
  fun tooLarge(maxBytes: Long): String = "This picture is too large. Pick one under ${maxBytes / BYTES_PER_MEGABYTE} MB."

  /** What a photo of [type] says that Android at API level [sdk] could not read. */
  fun unreadable(type: PhotoType, sdk: Int): String =
    if (type == PhotoType.AVIF && sdk < Build.VERSION_CODES.S) {
      "Android 11 and earlier cannot read AVIF pictures. Save it as PNG or JPEG and pick that."
    } else {
      "Android could not read this picture, which may be damaged. Save it as PNG or JPEG in another app and pick that."
    }
}
