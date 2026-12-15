// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The window class follows the window, never the device. Compact, narrower
// than COMPACT_WIDTH_PX or lower than COMPACT_HEIGHT_PX CSS pixels
// (useCompactWindow), has tabs for Home, Journal, Stats and Library (TABS in
// places.ts, useTabPlaces, useTabLink) and an app bar. Medium, from
// COMPACT_WIDTH_PX up to below EXPANDED_WIDTH_PX wide (useWindowClass), has
// the narrow rail.

import { useSyncExternalStore } from "react";
import { COMPACT_HEIGHT_PX, COMPACT_WIDTH_PX, EXPANDED_WIDTH_PX } from "./constants";
import { subscribeEnvironment, windowSize } from "./page-environment";

/** The windows that take the compact shell: narrow, or low as a phone held across. */
export const COMPACT_QUERY = `(max-width: ${COMPACT_WIDTH_PX - 1}px), (max-height: ${COMPACT_HEIGHT_PX - 1}px)`;
/** The windows narrower than a desktop's shell needs, which take the narrow rail unless they are compact. */
export const MEDIUM_QUERY = `(max-width: ${EXPANDED_WIDTH_PX - 1}px)`;
/** The windows low as a phone held across. */
const LOW_QUERY = `(max-height: ${COMPACT_HEIGHT_PX - 1}px)`;

/** The width classes of Material, which pick the shell. */
export type WindowClass = "compact" | "medium" | "expanded";

function subscribe(onChange: () => void) {
  const queries = [COMPACT_QUERY, MEDIUM_QUERY, LOW_QUERY].map((query) => window.matchMedia(query));
  for (const query of queries) query.addEventListener("change", onChange);
  const unsubscribe = subscribeEnvironment(onChange);
  return () => {
    for (const query of queries) query.removeEventListener("change", onChange);
    unsubscribe();
  };
}

function windowClass(): WindowClass {
  const size = windowSize();
  if (size) {
    if (size.width < COMPACT_WIDTH_PX || size.height < COMPACT_HEIGHT_PX) return "compact";
    return size.width < EXPANDED_WIDTH_PX ? "medium" : "expanded";
  }
  if (window.matchMedia(COMPACT_QUERY).matches) return "compact";
  return window.matchMedia(MEDIUM_QUERY).matches ? "medium" : "expanded";
}

/**
 * The class of the window, which picks the shell. The size of the window
 * decides, never the kind of device, so a desktop window, which never gets
 * that small, keeps its shell, and a phone held across gets the compact one.
 * On Android it is the size without the keyboard, so a tablet held across
 * keeps its rail while the player types.
 */
export function useWindowClass(): WindowClass {
  return useSyncExternalStore(subscribe, windowClass, () => "expanded");
}

/** Whether the window takes the compact shell. */
export function useCompactWindow(): boolean {
  return useWindowClass() === "compact";
}

function lowWindow(): boolean {
  const size = windowSize();
  return size ? size.height < COMPACT_HEIGHT_PX : window.matchMedia(LOW_QUERY).matches;
}

/** Whether the window is as low as a phone held across, which leaves little room for the page. */
export function useLowWindow(): boolean {
  return useSyncExternalStore(subscribe, lowWindow, () => false);
}
