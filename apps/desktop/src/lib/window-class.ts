// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useSyncExternalStore } from "react";
import { COMPACT_HEIGHT_PX, COMPACT_WIDTH_PX } from "./constants";

/** The windows that take the compact shell: narrow, or low as a phone held across. */
export const COMPACT_QUERY = `(max-width: ${COMPACT_WIDTH_PX - 1}px), (max-height: ${COMPACT_HEIGHT_PX - 1}px)`;

function subscribe(onChange: () => void) {
  const query = window.matchMedia(COMPACT_QUERY);
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}

/**
 * Whether the window takes the compact shell. The size of the window decides,
 * never the kind of device, so a desktop window, which never gets that small,
 * keeps its shell, and a phone held across gets the compact one.
 */
export function useCompactWindow(): boolean {
  return useSyncExternalStore(
    subscribe,
    () => window.matchMedia(COMPACT_QUERY).matches,
    () => false,
  );
}
