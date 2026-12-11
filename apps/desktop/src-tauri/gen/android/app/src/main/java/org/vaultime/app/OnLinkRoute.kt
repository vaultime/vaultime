// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import java.net.InetAddress

/** Whether a route of a network at home reaches its prefix directly, so every address in it is at home. */
object OnLinkRoute {
  /** Whether a route through `gateway` needs no router: it names the address of no host, or none. */
  fun direct(gateway: InetAddress?): Boolean = gateway == null || gateway.isAnyLocalAddress
}
