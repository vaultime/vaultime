// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useRef, useSyncExternalStore } from "react";
import { SHOWN_CHECK_MIN_MS } from "./constants";

function subscribe(onChange: () => void) {
  document.addEventListener("visibilitychange", onChange);
  return () => document.removeEventListener("visibilitychange", onChange);
}

/**
 * Whether the page is on screen. It turns false while the window sits in the
 * tray, so timers that only feed the screen can rest.
 */
export function usePageVisible(): boolean {
  return useSyncExternalStore(
    subscribe,
    () => document.visibilityState === "visible",
    () => true,
  );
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
