// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.os.Build
import androidx.core.content.ContextCompat
import java.net.Inet4Address
import org.json.JSONArray
import org.json.JSONObject

/**
 * The phone's networks at home: its IPv4 addresses on Wi-Fi or Ethernet with
 * the length of their prefix, never on mobile data or through a VPN, as
 * Android tells them without a permission. The network plugin and the pass
 * in the background both ask.
 */
object HomeNetworks {
  fun of(context: Context): JSONArray {
    val manager = context.getSystemService(ConnectivityManager::class.java)
    val networks = JSONArray()
    // Only this lists the networks beside the one a running VPN stands for.
    @Suppress("DEPRECATION")
    val all = manager.allNetworks
    for (network in all) {
      val capabilities = manager.getNetworkCapabilities(network) ?: continue
      if (!HomeTransport.at(capabilities::hasTransport)) {
        continue
      }
      val link = manager.getLinkProperties(network) ?: continue
      for (address in link.linkAddresses) {
        val ip = address.address as? Inet4Address ?: continue
        networks.put(JSONObject().put("address", ip.hostAddress).put("prefix", address.prefixLength))
      }
    }
    return networks
  }
}

/**
 * The prefixes the phone reaches directly on Wi-Fi or Ethernet, by its routes there that need no
 * router, as Android tells them without a permission. Android counts every address in them as at
 * home, also a global IPv6 one beside the phone. The network plugin and the pass in the
 * background both ask, so they decide alike whether a server stands at home.
 */
object OnLinkPrefixes {
  fun of(context: Context): JSONArray {
    val manager = context.getSystemService(ConnectivityManager::class.java)
    val prefixes = JSONArray()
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
        val prefix = JSONObject().put("address", destination.address.hostAddress)
        prefixes.put(prefix.put("prefix", destination.prefixLength))
      }
    }
    return prefixes
  }
}

/**
 * Whether Vaultime may reach devices at home, which Android 17 asks the
 * player as Nearby devices. Without it a connection there only times out.
 * Only the page can ask, the pass in the background only looks.
 */
object NearbyDevices {
  const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

  /** Android 17, the first to ask before an app reaches devices at home. */
  private const val FIRST_ASKING_SDK = 37

  fun granted(context: Context): Boolean =
    Build.VERSION.SDK_INT < FIRST_ASKING_SDK ||
      ContextCompat.checkSelfPermission(context, PERMISSION) == PackageManager.PERMISSION_GRANTED
}
