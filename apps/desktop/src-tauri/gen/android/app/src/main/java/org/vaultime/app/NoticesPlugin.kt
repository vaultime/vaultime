// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.IOException
import kotlin.concurrent.thread

/** The asset the app's Gradle build writes the notices in. Same as AndroidNotices.ASSET there. */
private const val NOTICES_ASSET = "third-party-notices.txt"

/**
 * Reads the third-party notices the build wrote into the app, with the Java
 * and Kotlin libraries Gradle packs, for Settings, About.
 */
@TauriPlugin
class NoticesPlugin(private val activity: Activity) : Plugin(activity) {
  /** Reads off the UI thread, where commands come in, as the notices run to most of a megabyte. */
  @Command
  fun read(invoke: Invoke) {
    thread(name = "vaultime-notices") {
      try {
        val text = activity.assets.open(NOTICES_ASSET).bufferedReader().use { it.readText() }
        invoke.resolve(JSObject().put("text", text))
      } catch (error: IOException) {
        invoke.reject("the notices could not be read: ${error.message}")
      }
    }
  }
}
