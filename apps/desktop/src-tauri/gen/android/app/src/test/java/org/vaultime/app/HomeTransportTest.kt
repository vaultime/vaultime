// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.net.NetworkCapabilities.TRANSPORT_CELLULAR
import android.net.NetworkCapabilities.TRANSPORT_ETHERNET
import android.net.NetworkCapabilities.TRANSPORT_VPN
import android.net.NetworkCapabilities.TRANSPORT_WIFI
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeTransportTest {
  private fun home(vararg transports: Int) = HomeTransport.at { it in transports }

  @Test
  fun wifiAndEthernetAreAtHome() {
    assertTrue(home(TRANSPORT_WIFI))
    assertTrue(home(TRANSPORT_ETHERNET))
  }

  @Test
  fun mobileDataAndVpnsAreNot() {
    assertFalse(home(TRANSPORT_CELLULAR))
    assertFalse(home(TRANSPORT_WIFI, TRANSPORT_VPN))
    assertFalse(home())
  }
}
