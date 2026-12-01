// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef } from "react";
import { onBackButtonPress, PHONE } from "./platform";

/** How each open dialog, menu or search closes, the newest last. */
const layers: Array<() => void> = [];
/** Unregisters the app from Android's back, once it took it over. */
let listening: Promise<() => Promise<void>> | null = null;

function onBack({ canGoBack }: { canGoBack: boolean }) {
  const close = layers.at(-1);
  if (close) close();
  else if (canGoBack) window.history.back();
}

/**
 * Takes Android's back over while something is open and gives it back once
 * nothing is, so on the first page back still leaves the app with Android's
 * own animation.
 */
function listen() {
  if (layers.length > 0 && !listening) {
    const asked: Promise<() => Promise<void>> = onBackButtonPress(onBack).then(
      (listener) => () => listener.unregister(),
      // Android keeps back, and the next layer to open asks again, unless a
      // newer request already took its place.
      () => {
        if (listening === asked) listening = null;
        return async () => {};
      },
    );
    listening = asked;
  } else if (layers.length === 0 && listening) {
    const stop = listening;
    listening = null;
    void stop.then((unregister) => unregister());
  }
}

/**
 * Lets Android's back close a dialog, menu or search while it is open, the
 * one opened last first, before back leaves the page under it. A desktop
 * closes them with Escape.
 */
export function useBackCloses(open: boolean, close: () => void) {
  const latest = useRef(close);
  useEffect(() => {
    latest.current = close;
  });
  useEffect(() => {
    if (!open || !PHONE) return;
    const layer = () => latest.current();
    layers.push(layer);
    listen();
    return () => {
      layers.splice(layers.indexOf(layer), 1);
      listen();
    };
  }, [open]);
}
