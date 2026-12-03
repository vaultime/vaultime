// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent } from "react";
import { TABS } from "./places";

/** The key that opens a place with Ctrl, or Command on a Mac: the tabs in their order, and Settings. */
export const PLACE_KEYS: Record<string, string> = {
  ...Object.fromEntries(TABS.map(({ place }, index) => [place, String(index + 1)])),
  "page-settings": ",",
};

/** The key that opens the list of shortcuts with Ctrl, or Command on a Mac. */
export const SHORTCUTS_KEY = "/";

/** What has the focus and takes keys of its own: fields, menus, dialogs and controls moved by arrow keys. */
const OWN_KEYS =
  'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [role="combobox"], [role="grid"], [role="radiogroup"], [role="slider"], [role="tablist"]';

/** Whether a key press is for what has the focus, rather than a shortcut of the app. */
export function keyIsTaken(event: KeyboardEvent): boolean {
  if (event.defaultPrevented) return true;
  return event.target instanceof Element && event.target.closest(OWN_KEYS) !== null;
}

/**
 * The place a press of Ctrl, or Command, and a key opens, by its id in
 * `PLACES`, or null. Digits count by where they sit, so a keyboard that
 * types them with Shift opens the places too.
 */
export function placeOf(event: KeyboardEvent): string | null {
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return null;
  const key = event.code.startsWith("Digit") ? event.code.slice("Digit".length) : event.key;
  return Object.keys(PLACE_KEYS).find((place) => PLACE_KEYS[place] === key) ?? null;
}

/** Whether a press opens the list of shortcuts, with Shift where a keyboard types the slash with it. */
export function opensShortcuts(event: KeyboardEvent): boolean {
  return (event.ctrlKey || event.metaKey) && !event.altKey && event.key === SHORTCUTS_KEY;
}

/** Which way a key steps through weeks or years: back, on, or 0 for any other key. */
export function stepOf(event: KeyboardEvent): -1 | 0 | 1 {
  // AltGr, which types the brackets on many keyboards, reads as Ctrl and Alt on Windows.
  const altGraph = event.getModifierState?.("AltGraph") ?? false;
  if (!altGraph && (event.ctrlKey || event.metaKey || event.altKey)) return 0;
  if (event.key === "[" || event.key === "ArrowLeft") return -1;
  if (event.key === "]" || event.key === "ArrowRight") return 1;
  return 0;
}

/** Steps a page back or on with [ and ] or the arrow keys, while no field, menu or dialog has the focus. */
export function useStepKeys(step: (by: -1 | 1) => void) {
  const onStep = useEffectEvent(step);
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      const by = stepOf(event);
      if (by === 0 || keyIsTaken(event)) return;
      event.preventDefault();
      onStep(by);
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
