// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package com.vaultime.app

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"

/** Android 17, the first to ask before an app reaches devices at home. */
private const val ASKS_FOR_LOCAL_NETWORK = 37

/**
 * Whether Vaultime may reach a server at home, which Android 17 asks the
 * player as Nearby devices. Without it a connection there only times out.
 */
@TauriPlugin(permissions = [Permission(strings = [LOCAL_NETWORK], alias = "localNetwork")])
class NetworkPlugin(private val activity: Activity) : Plugin(activity) {
  private fun granted(): Boolean =
    Build.VERSION.SDK_INT < ASKS_FOR_LOCAL_NETWORK ||
      ContextCompat.checkSelfPermission(activity, LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED

  private fun answer(invoke: Invoke) = invoke.resolve(JSObject().put("granted", granted()))

  @Command
  fun localNetwork(invoke: Invoke) = answer(invoke)

  /** Asks the player where Android still lets Vaultime ask. */
  @Command
  fun allowLocalNetwork(invoke: Invoke) {
    if (granted()) {
      answer(invoke)
    } else {
      requestPermissionForAlias("localNetwork", invoke, "localNetworkAnswered")
    }
  }

  @PermissionCallback
  fun localNetworkAnswered(invoke: Invoke) = answer(invoke)

  /** Opens Vaultime's page in Android's settings, once the player said no too often to be asked. */
  @Command
  fun openAppSettings(invoke: Invoke) {
    activity.startActivity(
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")),
    )
    invoke.resolve()
  }
}
