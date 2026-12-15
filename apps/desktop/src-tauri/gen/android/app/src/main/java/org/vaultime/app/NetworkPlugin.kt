// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Uri
import android.provider.Settings
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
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

  /**
   * The prefixes the phone reaches directly on Wi-Fi or Ethernet, by its routes there that need
   * no router, as Android tells them without a permission. Android counts every address in them
   * as at home, also a global IPv6 one beside the phone.
   */
  @Command
  fun onLink(invoke: Invoke) {
    val manager = activity.getSystemService(ConnectivityManager::class.java)
    val prefixes = JSArray()
    @Suppress("DEPRECATION")
    val all = manager.allNetworks
    for (network in all) {
      val capabilities = manager.getNetworkCapabilities(network) ?: continue
      if (!HomeTransport.at(capabilities::hasTransport)) {
        continue
      }
      val link = manager.getLinkProperties(network) ?: continue
      for (route in link.routes) {
        if (!OnLinkRoute.direct(route.gateway)) {
          continue
        }
        val destination = route.destination
        val prefix = JSObject().put("address", destination.address.hostAddress)
        prefixes.put(prefix.put("prefix", destination.prefixLength))
      }
    }
    invoke.resolve(JSObject().put("prefixes", prefixes))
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
