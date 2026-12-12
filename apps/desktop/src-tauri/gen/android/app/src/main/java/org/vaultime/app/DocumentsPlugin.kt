// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import android.database.Cursor
import android.graphics.Bitmap
import android.graphics.ColorSpace
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.Executors

@InvokeArg
class DocumentArgs {
  var uri: String = ""
  var path: String = ""
  var maxBytes: Long = Long.MAX_VALUE
  // Longest side of a photo turned into PNG, which only a picture names.
  var maxSidePx: Int = 0
}

/**
 * Copies files of the core to and from the documents the player picks in
 * Android's file picker, which hands Vaultime a `content://` address and
 * no path. The core reads and writes files in its cache only.
 */
@TauriPlugin
class DocumentsPlugin(private val activity: Activity) : Plugin(activity) {
  // A backup takes a while to copy, which would hold up the UI thread.
  private val background = Executors.newSingleThreadExecutor()

  private fun inBackground(invoke: Invoke, work: () -> Unit) {
    background.execute {
      try {
        work()
      } catch (error: Exception) {
        invoke.reject(error.message ?: error.javaClass.name)
      }
    }
  }

  /**
   * Copies the file at `path` into the document at `uri`, which the player
   * picked to save to. A copy that fails removes the document, which then
   * holds part of the file at most.
   */
  @Command
  fun saveTo(invoke: Invoke) {
    val args = invoke.parseArgs(DocumentArgs::class.java)
    inBackground(invoke) {
      val uri = picked(args.uri)
      val output = writer(uri)
      try {
        output.use { File(args.path).inputStream().use { input -> input.copyTo(it) } }
      } catch (error: Exception) {
        remove(uri)
        throw error
      }
      invoke.resolve(JSObject().put("name", displayName(uri)))
    }
  }

  /**
   * Removes the document at `uri` that the player picked to save to while
   * it is still empty, as after a save that failed before the copy. One
   * that holds anything, like a file the player chose to replace, stays.
   */
  @Command
  fun removeUnsaved(invoke: Invoke) {
    val args = invoke.parseArgs(DocumentArgs::class.java)
    inBackground(invoke) {
      val uri = picked(args.uri)
      if (queried(uri, OpenableColumns.SIZE) { it.getLong(0) } == 0L) remove(uri)
      invoke.resolve()
    }
  }

  /**
   * Copies the document at `uri`, which the player picked to open, to the
   * file at `path`, at most `maxBytes` of it. One its provider names as
   * larger is refused before any of it is copied.
   */
  @Command
  fun openFrom(invoke: Invoke) {
    val args = invoke.parseArgs(DocumentArgs::class.java)
    inBackground(invoke) {
      val uri = picked(args.uri)
      copyIn(uri, File(args.path), args.maxBytes, BoundedCopy.TOO_LARGE)
      invoke.resolve(JSObject().put("name", displayName(uri)))
    }
  }

  /**
   * Copies the picture at `uri` as [openFrom] does. A photo the core cannot
   * read, like HEIC, then becomes a PNG in its place, no longer than
   * `maxSidePx` on either side, and the answer says so. Only the copy is
   * decoded, so the size bound holds for what Android reads too.
   */
  @Command
  fun openPictureFrom(invoke: Invoke) {
    val args = invoke.parseArgs(DocumentArgs::class.java)
    inBackground(invoke) {
      val uri = picked(args.uri)
      val picture = File(args.path)
      copyIn(uri, picture, args.maxBytes, Pictures.tooLarge(args.maxBytes))
      val type = picture.inputStream().use { Pictures.type(Pictures.head(it)) }
      if (type != null) turnIntoPng(picture, type, args.maxSidePx)
      invoke.resolve(JSObject().put("name", displayName(uri)).put("png", type != null))
    }
  }

  /** The document at [address], which the picker handed over, see [PickedDocuments.accepts]. */
  private fun picked(address: String): Uri {
    val uri = Uri.parse(address)
    if (!PickedDocuments.accepts(uri.scheme, uri.authority, activity.packageName)) {
      throw IOException(PickedDocuments.REFUSED)
    }
    return uri
  }

  /** Copies the document at [uri] into [file], at most [maxBytes] of it, else says [tooLarge]. */
  private fun copyIn(uri: Uri, file: File, maxBytes: Long, tooLarge: String) {
    val size = queried(uri, OpenableColumns.SIZE) { it.getLong(0) }
    val input = granted { activity.contentResolver.openInputStream(uri) }
      ?: throw IOException("Android did not let Vaultime read the file you picked.")
    input.use { BoundedCopy.copy(it, size, maxBytes, tooLarge) { file.outputStream() } }
  }

  /**
   * Writes the photo of [type] in [file] over it as a PNG, scaled down to
   * [maxSidePx] on its longest side. Its pixels come in sRGB and 8 bits,
   * as the core reads every picture, also one from a wider color space or
   * in 10 bits.
   */
  private fun turnIntoPng(file: File, type: PhotoType, maxSidePx: Int) {
    val decoded = try {
      ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
        val fitted = Pictures.fitted(info.size.width, info.size.height, maxSidePx)
        decoder.setTargetSize(fitted.width, fitted.height)
        decoder.setTargetColorSpace(ColorSpace.get(ColorSpace.Named.SRGB))
        // Pixels in memory, which compress reads, never on the graphics chip.
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
      }
    } catch (error: Exception) {
      throw IOException(Pictures.unreadable(type, Build.VERSION.SDK_INT), error)
    }
    val pixels = if (decoded.config == Bitmap.Config.ARGB_8888) decoded else decoded.copy(Bitmap.Config.ARGB_8888, false)
    try {
      val written = pixels != null && file.outputStream().use { pixels.compress(Bitmap.CompressFormat.PNG, PNG_QUALITY, it) }
      if (!written) throw IOException("Android could not turn the picture into PNG. Save it as PNG or JPEG and pick that.")
    } finally {
      if (pixels !== decoded) pixels?.recycle()
      decoded.recycle()
    }
  }

  /** The document opened to be written from its start. Some providers know no truncating mode. */
  private fun writer(uri: Uri): OutputStream {
    val resolver = activity.contentResolver
    return granted { resolver.openOutputStream(uri, "wt") }
      ?: granted { resolver.openOutputStream(uri, "w") }
      ?: throw IOException("Android did not let Vaultime write to the file you picked. Pick another place.")
  }

  /** What `open` gives, or null where the picker granted no access or the provider refused the mode. */
  private fun <T> granted(open: () -> T?): T? =
    try {
      open()
    } catch (_: SecurityException) {
      null
    } catch (_: FileNotFoundException) {
      null
    } catch (_: IllegalArgumentException) {
      null
    }

  /** The name the picker showed for `uri`, where its provider tells it. */
  private fun displayName(uri: Uri): String? = queried(uri, OpenableColumns.DISPLAY_NAME) { it.getString(0) }

  /** What `read` takes from the `column` of `uri`, where its provider tells it. */
  private fun <T> queried(uri: Uri, column: String, read: (Cursor) -> T): T? =
    try {
      activity.contentResolver
        .query(uri, arrayOf(column), null, null, null)
        ?.use { cursor -> if (cursor.moveToFirst() && !cursor.isNull(0)) read(cursor) else null }
    } catch (_: Exception) {
      null
    }

  /** Removes the document at `uri`, where its provider lets Vaultime. */
  private fun remove(uri: Uri) {
    try {
      DocumentsContract.deleteDocument(activity.contentResolver, uri)
    } catch (_: Exception) {
      // A provider that refuses keeps the document.
    }
  }
}
