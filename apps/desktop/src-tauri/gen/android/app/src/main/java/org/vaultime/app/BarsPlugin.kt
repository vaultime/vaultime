// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.util.Log
import android.view.WindowManager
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

@InvokeArg
class SecureArgs {
  var secure: Boolean = false
}

/**
 * Gives the strips under the system bars the window tone of the page, which
 * shows there as the window behind it, and icons that stand out on it, and
 * keeps the window out of screenshots while it shows a secret.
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

  /** Keeps the window out of screenshots, recordings and the recent apps while `secure`. */
  @Command
  fun secure(invoke: Invoke) {
    val args = invoke.parseArgs(SecureArgs::class.java)
    val window = activity.window
    if (args.secure) {
      window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    } else {
      window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }
    invoke.resolve()
  }
}
