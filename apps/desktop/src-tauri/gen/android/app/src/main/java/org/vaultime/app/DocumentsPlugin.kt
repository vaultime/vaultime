// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import android.database.Cursor
import android.net.Uri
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
      val uri = Uri.parse(args.uri)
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
      val uri = Uri.parse(args.uri)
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
      val uri = Uri.parse(args.uri)
      copyIn(uri, File(args.path), args.maxBytes, BoundedCopy.TOO_LARGE)
      invoke.resolve(JSObject().put("name", displayName(uri)))
    }
  }

  /** Copies the picture at `uri` as [openFrom] does, with a message of its own for one too large. */
  @Command
  fun openPictureFrom(invoke: Invoke) {
    val args = invoke.parseArgs(DocumentArgs::class.java)
    inBackground(invoke) {
      val uri = Uri.parse(args.uri)
      copyIn(uri, File(args.path), args.maxBytes, Pictures.tooLarge(args.maxBytes))
      invoke.resolve(JSObject().put("name", displayName(uri)))
    }
  }

  /** Copies the document at [uri] into [file], at most [maxBytes] of it, else says [tooLarge]. */
  private fun copyIn(uri: Uri, file: File, maxBytes: Long, tooLarge: String) {
    val size = queried(uri, OpenableColumns.SIZE) { it.getLong(0) }
    val input = granted { activity.contentResolver.openInputStream(uri) }
      ?: throw IOException("Android did not let Vaultime read the file you picked.")
    input.use { BoundedCopy.copy(it, size, maxBytes, tooLarge) { file.outputStream() } }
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
