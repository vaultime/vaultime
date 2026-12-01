// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package com.vaultime.app

import android.app.Activity
import android.app.UiModeManager
import android.os.Build
import android.util.Log
import android.view.ViewGroup
import android.webkit.WebView
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.ScriptHandler
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.Locale

/** The tag of what Vaultime logs from Kotlin, which the smoke test reads. */
internal const val LOG_TAG = "Vaultime"

// WebView's text zoom that leaves fonts at the size the page gives them.
private const val FULL_SIZE_PERCENT = 100

/**
 * Keeps the page clear of the system bars, the cutout and the keyboard, and
 * tells it about the screen around it, as `env()` would in a browser, with
 * CSS variables on its root: `--inset-top`, `--inset-right`,
 * `--inset-bottom` and `--inset-left` for bars over the page,
 * `--gesture-left`, `--gesture-right` and `--gesture-bottom` for the strips
 * where a swipe means back or home, `--keyboard` for the height of the
 * keyboard, which the page already sits above, so it can make room,
 * `--window-width` and `--window-height` for the size of the page without
 * the keyboard, which picks its shell, so typing never changes it, all in
 * CSS pixels, `--os-contrast` for the contrast the system asks for, from 0
 * to 1, and `--os-text-scale` for the text size the player picked. Fires
 * `page-environment` on the window after each change.
 *
 * WebView reports bars to `env(safe-area-inset-*)` only from version 140
 * and the keyboard only from 139, and never the gesture strips, so the
 * activity moves the page out from under the bars and the keyboard itself,
 * as a desktop window would. The page then sees no bars over it. WebView
 * would also grow every font by the text size and leave the boxes around
 * them as they are, so the page grows its text itself instead.
 */
class PageEnvironment(private val activity: Activity, private val webView: WebView) {
  private var margins = Insets.NONE
  private var sent = ""
  private var startScript: ScriptHandler? = null
  // Set when the screen changed, so the page is told even what it knew.
  private var told = true
  private val webViewVersion by lazy { WebViewCompat.getCurrentWebViewPackage(activity)?.versionName ?: "unknown" }
  // Made only from Android 14 on, which has the listener.
  private var contrastChanged: Any? = null

  fun attach() {
    // Once for each page the activity makes, which the smoke test reads.
    Log.i(LOG_TAG, "page environment attached")
    webView.settings.textZoom = FULL_SIZE_PERCENT
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
      val listener = UiModeManager.ContrastChangeListener { refresh() }
      contrastChanged = listener
      activity.getSystemService(UiModeManager::class.java).addContrastChangeListener(activity.mainExecutor, listener)
    }
    val window = activity.window.decorView
    // A window that changes size with the same bars, as in split screen,
    // brings no new insets of its own.
    window.addOnLayoutChangeListener { _, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom ->
      if (right - left != oldRight - oldLeft || bottom - top != oldBottom - oldTop) ViewCompat.requestApplyInsets(webView)
    }
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime())
      val gestures = insets.getInsets(WindowInsetsCompat.Type.systemGestures())
      // A floating keyboard covers nothing at the bottom and moves nothing.
      val typing = insets.isVisible(WindowInsetsCompat.Type.ime()) && keyboard.bottom > 0
      val bottom = if (typing) maxOf(bars.bottom, keyboard.bottom) else bars.bottom
      val next = Insets.of(bars.left, bars.top, bars.right, bottom)
      val params = view.layoutParams as? ViewGroup.MarginLayoutParams
      if (params != null && next != margins) {
        margins = next
        params.setMargins(next.left, next.top, next.right, next.bottom)
        view.layoutParams = params
      }
      send(
        linkedMapOf(
          "--inset-top" to cssPx(0),
          "--inset-right" to cssPx(0),
          "--inset-bottom" to cssPx(0),
          "--inset-left" to cssPx(0),
          "--gesture-left" to cssPx(maxOf(gestures.left - next.left, 0)),
          "--gesture-right" to cssPx(maxOf(gestures.right - next.right, 0)),
          "--gesture-bottom" to cssPx(maxOf(gestures.bottom - next.bottom, 0)),
          "--keyboard" to cssPx(if (typing) keyboard.bottom else 0),
          "--window-width" to cssPx(maxOf(windowWidth() - bars.left - bars.right, 0)),
          "--window-height" to cssPx(maxOf(windowHeight() - bars.top - bars.bottom, 0)),
          "--os-contrast" to String.format(Locale.ROOT, "%.2f", contrast()),
          "--os-text-scale" to String.format(Locale.ROOT, "%.2f", activity.resources.configuration.fontScale),
        ),
      )
      // Zeroed rather than consumed, so WebView keeps no padding of its own
      // for what the margins already cleared.
      val clear = WindowInsetsCompat.Builder(insets)
        .setInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(), Insets.NONE)
        .setInsets(WindowInsetsCompat.Type.ime(), Insets.NONE)
        .setVisible(WindowInsetsCompat.Type.ime(), false)
        .build()
      ViewCompat.onApplyWindowInsets(view, clear)
    }
  }

  fun detach() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
      val listener = contrastChanged as? UiModeManager.ContrastChangeListener ?: return
      activity.getSystemService(UiModeManager::class.java).removeContrastChangeListener(listener)
      contrastChanged = null
    }
  }

  // The window's size as of the insets that come with it. From Android 11 on
  // the window knows it before its views are laid out again, as after
  // turning or unfolding.
  private fun windowWidth(): Int =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) activity.windowManager.currentWindowMetrics.bounds.width() else activity.window.decorView.width

  private fun windowHeight(): Int =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) activity.windowManager.currentWindowMetrics.bounds.height() else activity.window.decorView.height

  /** The contrast the player asked for from Android 14 on, which runs from -1 to 1, as 0 to 1. */
  private fun contrast(): Float {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) return 0f
    return activity.getSystemService(UiModeManager::class.java).contrast.coerceIn(0f, 1f)
  }

  /** Asks again after the screen changed, such as its density or text size. */
  fun refresh() {
    told = false
    ViewCompat.requestApplyInsets(webView)
  }

  /**
   * Sets the values on the page shown now and on every page loaded later,
   * before its own scripts run. Says in the log whether the page took them.
   */
  private fun send(css: Map<String, String>) {
    val script = buildString {
      append("(() => { const root = document.documentElement; if (!root) return false; ")
      for ((name, value) in css) append("root.style.setProperty('$name', '$value'); ")
      append("window.dispatchEvent(new Event('page-environment')); return true; })()")
    }
    if (script == sent && told) return
    told = true
    if (script != sent && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
      startScript?.remove()
      startScript = WebViewCompat.addDocumentStartJavaScript(webView, script, setOf("*"))
    }
    sent = script
    val margin = "WebView $webViewVersion, margins ${margins.left} ${margins.top} ${margins.right} ${margins.bottom}"
    val summary = css.entries.joinToString(", ") { (name, value) -> "$name $value" }
    webView.evaluateJavascript(script) { took -> Log.i(LOG_TAG, "page environment $margin, $summary, the page took it: $took") }
  }

  /** Device pixels as CSS pixels. */
  private fun cssPx(px: Int) = String.format(Locale.ROOT, "%.2fpx", px / activity.resources.displayMetrics.density)

  /** Sets the values again on a page that just loaded, for WebViews without start scripts. */
  fun pageChanged() {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT) && sent.isNotEmpty()) {
      webView.evaluateJavascript(sent, null)
    }
  }
}
