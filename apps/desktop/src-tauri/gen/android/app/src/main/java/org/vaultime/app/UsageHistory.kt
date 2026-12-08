// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.Manifest
import android.app.AppOpsManager
import android.app.usage.UsageEvents
import android.app.usage.UsageStatsManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Process
import android.os.SystemClock
import android.provider.Settings
import org.json.JSONObject

/**
 * Android's usage history as it is: when apps came to the front and left
 * it. What makes a session is decided in the core, this only reads.
 */
object UsageHistory {
  // The event types the core counts, the same as in its usage/events.rs,
  // which a test of the core checks. Activity events only of the games:
  // resumed, paused and stopped.
  private val APP_KINDS = setOf(1, 2, 23)
  // The screen and the phone's own events, whichever app they name.
  private val SYSTEM_KINDS = setOf(16, 26, 27)

  /**
   * Whether the player gave Vaultime usage access in Android's settings,
   * by the rule Android's usage service itself follows: the op decides,
   * and while it is left at its default the permission does.
   */
  fun hasAccess(context: Context): Boolean {
    val ops = context.getSystemService(Context.APP_OPS_SERVICE) as AppOpsManager
    // The name Android 16 went back to, which runs the same check on older
    // versions.
    val mode = ops.checkOpNoThrow(
      AppOpsManager.OPSTR_GET_USAGE_STATS,
      Process.myUid(),
      context.packageName,
    )
    if (mode == AppOpsManager.MODE_DEFAULT) {
      return context.checkSelfPermission(Manifest.permission.PACKAGE_USAGE_STATS) == PackageManager.PERMISSION_GRANTED
    }
    return mode == AppOpsManager.MODE_ALLOWED
  }

  /** Android's count of the phone's starts, null on a phone that keeps none. */
  fun bootCount(context: Context): Long? =
    Settings.Global.getString(context.contentResolver, Settings.Global.BOOT_COUNT)?.toLongOrNull()

  /** The phone's clock with the wall clock at [wallMs], read just before. */
  fun clock(context: Context, wallMs: Long): PhoneClock? {
    val sinceBootMs = SystemClock.elapsedRealtime()
    return bootCount(context)?.let { PhoneClock(it, wallMs - sinceBootMs) }
  }

  /**
   * The events from `fromMs` to `toMs` of the apps in `packages`, and the
   * screen's and the phone's own, in the order Android recorded them, as
   * JSON objects in the shape the core reads.
   */
  fun read(context: Context, fromMs: Long, toMs: Long, packages: Set<String>): List<JSONObject> {
    val manager = context.getSystemService(Context.USAGE_STATS_SERVICE) as UsageStatsManager
    val events = manager.queryEvents(fromMs, toMs) ?: return emptyList()
    val event = UsageEvents.Event()
    val read = mutableListOf<JSONObject>()
    while (events.hasNextEvent()) {
      events.getNextEvent(event)
      val kind = event.eventType
      val packageName = event.packageName ?: ""
      if ((kind in APP_KINDS && packageName in packages) || kind in SYSTEM_KINDS) {
        read.add(
          JSONObject()
            .put("kind", kind)
            .put("at_ms", event.timeStamp)
            .put("package", packageName)
            .put("class", event.className ?: ""),
        )
      }
    }
    return read
  }
}
