// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { CAN } from "./platform";
import { windowPainted, windowShowWaiting } from "./tauri";
import { logFailure } from "./utils";

/**
 * Tells the core once the page painted for a show of the window, which the
 * window waits for, so it never comes up before its page drew. The core
 * makes the webview visible before it shows the window, so the page asks
 * whenever it comes on screen, at start and back from the tray. Its answer
 * waits two frames: the first callback runs before the frame that holds
 * the page, the second once that frame was drawn. A show whose wait ran
 * out still takes the answer, so the log keeps how late the page painted.
 */
export function usePaintReport() {
  useEffect(() => {
    if (!CAN.runInBackground) return;
    let live = true;
    let frame = 0;
    const answer = (show: number) => {
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => {
          if (live) windowPainted(show).catch(logFailure("telling the core the page painted"));
        });
      });
    };
    const ask = () => {
      if (document.visibilityState !== "visible") return;
      windowShowWaiting()
        .then((show) => {
          if (live && show !== null) answer(show);
        })
        .catch(logFailure("asking whether the window waits for the page"));
    };
    ask();
    document.addEventListener("visibilitychange", ask);
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", ask);
    };
  }, []);
}
