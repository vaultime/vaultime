// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { WINDOW_WAIT_EVENT } from "./constants";
import { CAN, listen, PAINTS_HIDDEN } from "./platform";
import { windowPainted, windowShowWaiting } from "./tauri";
import { noteSight } from "./use-page-visible";
import { logFailure } from "./utils";

/**
 * Tells the core once the page painted for a show of the window, which the
 * window waits for, so it never comes up before its page drew. The core
 * makes the webview visible before it shows the window, so the page asks
 * whenever it comes on screen, at start and back from the tray. Its answer
 * waits two frames: the first callback runs before the frame that holds
 * the page, the second once that frame was drawn. A show whose wait ran
 * out still takes the answer, so the log keeps how late the page painted.
 * The core's answer also says whether the page paints out of sight, as for
 * its first frame at a start in the tray, which `usePageVisible` then
 * holds, and the core asks the page again once a show took that over. The
 * page asks once more once it listens for that, as a show may come before,
 * and only the answer to its newest question counts, as two may come back
 * in either order.
 */
export function usePaintReport() {
  useEffect(() => {
    if (!CAN.runInBackground) return;
    let live = true;
    let frame = 0;
    let asked = 0;
    const newest = (question: number) => live && question === asked;
    const answer = (show: number, question: number) => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => {
          if (newest(question)) windowPainted(show).catch(logFailure("telling the core the page painted"));
        });
      });
    };
    const ask = () => {
      if (document.visibilityState !== "visible") return;
      const question = ++asked;
      // A page that just came on screen may be awake out of sight.
      if (PAINTS_HIDDEN) noteSight("asking");
      windowShowWaiting()
        .then((wait) => {
          if (!newest(question)) return;
          noteSight(wait?.away ? "away" : "here");
          if (wait !== null) answer(wait.show, question);
        })
        .catch((error: unknown) => {
          logFailure("asking whether the window waits for the page")(error);
          if (newest(question)) noteSight("here");
        });
    };
    ask();
    document.addEventListener("visibilitychange", ask);
    const stop = listen(WINDOW_WAIT_EVENT, ask).then(
      (unlisten) => {
        ask();
        return unlisten;
      },
      (error: unknown) => {
        logFailure("listening for shows of the window")(error);
        return undefined;
      },
    );
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", ask);
      void stop.then((unlisten) => unlisten?.());
    };
  }, []);
}
