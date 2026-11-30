// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package com.vaultime.app

import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.util.Log
import androidx.core.view.WindowCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class PaintArgs {
  var color: String = ""
  var lightIcons: Boolean = true
}

/**
 * Gives the strips under the system bars the window tone of the page, which
 * shows there as the window behind it, and icons that stand out on it.
 */
@TauriPlugin
class BarsPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun paint(invoke: Invoke) {
    val args = invoke.parseArgs(PaintArgs::class.java)
    val color = try {
      Color.parseColor(args.color)
    } catch (error: IllegalArgumentException) {
      invoke.reject("not a color: ${args.color}")
      return
    }
    val window = activity.window
    window.setBackgroundDrawable(ColorDrawable(color))
    WindowCompat.getInsetsController(window, window.decorView).apply {
      isAppearanceLightStatusBars = !args.lightIcons
      isAppearanceLightNavigationBars = !args.lightIcons
    }
    Log.i(LOG_TAG, "the bars take ${args.color} with ${if (args.lightIcons) "light" else "dark"} icons")
    invoke.resolve()
  }
}
