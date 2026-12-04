// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.os.Build
import androidx.core.content.UnusedAppRestrictionsConstants
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit

/** Whether Android pauses Vaultime once it stays unopened for a few months. */
object PauseCheck {
  /**
   * From Android 12 on, by what androidx answers in [status], awaited
   * [timeoutMs] at most. Earlier versions only take back permissions, which
   * the daily copy needs none of, and there androidx would ask a Play
   * service that may never answer, so they are not asked.
   */
  fun pauses(sdk: Int, timeoutMs: Long, status: () -> Future<Int>): Boolean =
    sdk >= Build.VERSION_CODES.S &&
      status().get(timeoutMs, TimeUnit.MILLISECONDS) == UnusedAppRestrictionsConstants.API_31
}
