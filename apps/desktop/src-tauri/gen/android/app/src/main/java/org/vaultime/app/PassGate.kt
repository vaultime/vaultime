// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import androidx.work.ListenableWorker

/** What the worker of the pass in the background decides before and after the core runs. */
object PassGate {
  /**
   * How often a pass that owes work tries again before the next hourly run
   * takes over, as WorkManager would otherwise stretch its wait up to five
   * hours over a long outage, as of a server at home while the phone is away.
   */
  const val RETRIES = 3

  /**
   * Whether the core runs a pass: never while Vaultime is [inFront], as its
   * page syncs then, else while [playWaits], as a copy, this run's or an
   * earlier one's, brought play no pass handed on yet, for a [retry] of
   * work owed, or [afterClosing], as Vaultime may have changed something
   * just before it left the screen.
   */
  fun runs(inFront: Boolean, playWaits: Boolean, retry: Boolean, afterClosing: Boolean): Boolean =
    !inFront && (playWaits || retry || afterClosing)

  /**
   * Whether a pass that handed back [outcome] read the play its copy left
   * waiting and handed it on. Play a server or a computer at home did not
   * take keeps waiting, so the hourly run tries again, as once the phone is
   * back home.
   */
  fun handedOn(outcome: Int): Boolean = outcome == PhoneSync.DONE

  /**
   * What WorkManager does after the try [attempt], counted from 0, of a pass
   * that handed back [outcome]: tries again while work is owed, [RETRIES]
   * times at most.
   */
  fun result(outcome: Int, attempt: Int): ListenableWorker.Result =
    if (outcome == PhoneSync.OWED && attempt < RETRIES) {
      ListenableWorker.Result.retry()
    } else {
      ListenableWorker.Result.success()
    }
}
