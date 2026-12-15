// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useRef, useSyncExternalStore } from "react";
import { SHOWN_CHECK_MIN_MS } from "./constants";
import { PAINTS_HIDDEN } from "./platform";

/**
 * Where the core says the page is: `asking` until it answered which show
 * the page paints for, `away` while the page paints its first frame in a
 * hidden window, as at a start in the tray, and `here` otherwise. Where the
 * window shows at once, the page is here whenever it is visible.
 */
export type Sight = "asking" | "away" | "here";

let sight: Sight = PAINTS_HIDDEN ? "asking" : "here";
const sightWatchers = new Set<() => void>();

/** Takes where the core says the page is, see `usePaintReport`. */
export function noteSight(next: Sight) {
  if (next === sight) return;
  sight = next;
  for (const watcher of sightWatchers) watcher();
}

function subscribe(onChange: () => void) {
  document.addEventListener("visibilitychange", onChange);
  sightWatchers.add(onChange);
  return () => {
    document.removeEventListener("visibilitychange", onChange);
    sightWatchers.delete(onChange);
  };
}

/**
 * Whether the page is on screen now: not while the window sits in the tray,
 * nor while the page paints its first frame out of sight or the core has
 * not said yet that it does not, as the webview is visible then in a
 * hidden window.
 */
export function isPageVisible(): boolean {
  return document.visibilityState === "visible" && sight === "here";
}

/**
 * Whether the page is on screen, see `isPageVisible`, so timers that only
 * feed the screen can rest while it is not.
 */
export function usePageVisible(): boolean {
  return useSyncExternalStore(subscribe, isPageVisible, () => true);
}

/**
 * Runs `run` each time the page comes on screen or the window gets the
 * focus back, at most every SHOWN_CHECK_MIN_MS, so a window that waited in
 * the tray or behind a game for hours, also since a start in the tray,
 * shows what came in meanwhile at once. The caller's own check at start
 * counts as the first.
 */
export function useOnShown(run: () => void) {
  const visible = usePageVisible();
  const last = useRef(0);
  const shown = useEffectEvent(() => {
    if (Date.now() - last.current < SHOWN_CHECK_MIN_MS) return;
    last.current = Date.now();
    run();
  });
  useEffect(() => {
    last.current = Date.now();
  }, []);
  useEffect(() => {
    if (visible) shown();
  }, [visible]);
  // A window behind a game stays visible, so only the focus says it is back.
  useEffect(() => {
    const focused = () => shown();
    window.addEventListener("focus", focused);
    return () => window.removeEventListener("focus", focused);
  }, []);
}
