// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.net.NetworkCapabilities

/** Whether a network is one at home: Wi-Fi or Ethernet, never mobile data or a VPN. */
object HomeTransport {
  /** Whether a network whose transports `has` tells is at home. */
  fun at(has: (Int) -> Boolean): Boolean =
    !has(NetworkCapabilities.TRANSPORT_VPN) &&
      (has(NetworkCapabilities.TRANSPORT_WIFI) || has(NetworkCapabilities.TRANSPORT_ETHERNET))
}
