package com.vaultime.app

import android.content.res.Configuration
import android.graphics.Color
import android.os.Bundle
import android.webkit.WebView
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  private var environment: PageEnvironment? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // Light icons over the graphite window whatever the system theme, and
    // Android's own scrim behind three button navigation.
    enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
    window.isNavigationBarContrastEnforced = true
    super.onCreate(savedInstanceState)
  }

  override fun onWebViewCreate(webView: WebView) {
    environment = PageEnvironment(this, webView).also { it.attach() }
  }

  override fun onWebViewHistoryChanged(webView: WebView) {
    super.onWebViewHistoryChanged(webView)
    environment?.pageChanged()
  }

  override fun onDestroy() {
    environment?.detach()
    super.onDestroy()
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    environment?.refresh()
  }
}
