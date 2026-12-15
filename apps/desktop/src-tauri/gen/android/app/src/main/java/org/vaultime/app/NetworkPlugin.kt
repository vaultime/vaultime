// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * Whether Vaultime may reach a server at home, which Android 17 asks the
 * player as Nearby devices, see [NearbyDevices].
 */
@TauriPlugin(permissions = [Permission(strings = [NearbyDevices.PERMISSION], alias = "localNetwork")])
class NetworkPlugin(private val activity: Activity) : Plugin(activity) {
  private fun granted(): Boolean = NearbyDevices.granted(activity)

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

  /** The phone's networks at home, see [HomeNetworks]. */
  @Command
  fun homeNetworks(invoke: Invoke) {
    invoke.resolve(JSObject().put("networks", HomeNetworks.of(activity)))
  }

  /** The prefixes the phone reaches directly, see [OnLinkPrefixes]. */
  @Command
  fun onLink(invoke: Invoke) {
    invoke.resolve(JSObject().put("prefixes", OnLinkPrefixes.of(activity)))
  }

  /** Opens Vaultime's page in Android's settings, once the player said no too often to be asked. */
  @Command
  fun openAppSettings(invoke: Invoke) {
    activity.startActivity(
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")),
    )
    invoke.resolve()
  }
}
