// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.net.InetAddress
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OnLinkRouteTest {
  private fun direct(gateway: String?) = OnLinkRoute.direct(gateway?.let(InetAddress::getByName))

  @Test
  fun routesWithoutRouterAreDirect() {
    assertTrue(direct(null))
    assertTrue(direct("0.0.0.0"))
    assertTrue(direct("::"))
  }

  @Test
  fun routesThroughRouterAreNot() {
    assertFalse(direct("192.168.1.1"))
    assertFalse(direct("fe80::1"))
  }
}
