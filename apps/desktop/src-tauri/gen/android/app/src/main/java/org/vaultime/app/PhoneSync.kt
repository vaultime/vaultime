// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.content.Context
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The core's pass in the background: read play, back up, sync and merge
 * while Vaultime is closed. It runs in the app's process, on the core the
 * window shares when it opens, see `phone/pass.rs` in the core. Loading
 * the core's library starts nothing by itself.
 */
class PhoneSync {
  companion object {
    // What a pass hands back, the same as PHONE_PASS_DONE, PHONE_PASS_OWED
    // and PHONE_PASS_WAITS in the core's constants.rs, which a test checks.
    const val DONE = 0
    const val OWED = 1
    const val WAITS = 2

    init {
      System.loadLibrary("vaultime_lib")
    }

    /**
     * Runs one pass on the data folder [dataDir] with what the phone told
     * in [snapshot], JSON, and returns [OWED] when work is owed, which
     * WorkManager tries again, [WAITS] when the play its copy brought
     * still waits for a later pass, else [DONE]. It starts no further step
     * once [stopped], the worker's own flag, is set. It never throws.
     */
    external fun pass(context: Context, dataDir: String, snapshot: String, stopped: AtomicBoolean): Int
  }
}
