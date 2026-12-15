// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent } from "react";
import { MAC } from "@/lib/platform";
import { TABS } from "./places";

/** The key that opens a place with Ctrl, or Command on a Mac: the tabs in their order, and Settings. */
export const PLACE_KEYS: Record<string, string> = {
  ...Object.fromEntries(TABS.map(({ place }, index) => [place, String(index + 1)])),
  "page-settings": ",",
};

/** The key that opens the list of shortcuts with Ctrl, or Command on a Mac. */
export const SHORTCUTS_KEY = "/";

/** Dialogs, which keep what was typed in them while they are open. */
const DIALOGS = '[role="dialog"], [role="alertdialog"]';

/** What has the focus and takes keys of its own: fields, menus, dialogs and controls moved by arrow keys. */
const OWN_KEYS = `input, textarea, select, [contenteditable]:not([contenteditable="false"]), ${DIALOGS}, [role="menu"], [role="listbox"], [role="combobox"], [role="grid"], [role="radiogroup"], [role="slider"], [role="tablist"]`;

/** Whether a key press is for what has the focus, rather than a shortcut of the app. */
export function keyIsTaken(event: KeyboardEvent): boolean {
  if (event.defaultPrevented) return true;
  return event.target instanceof Element && event.target.closest(OWN_KEYS) !== null;
}

/**
 * Whether a dialog other than the command palette, which carries
 * `data-palette`, is open, under the palette too. A shortcut that leaves the
 * page waits for it, as the page would take what was typed there along.
 */
export function dialogOpen(): boolean {
  return [...document.querySelectorAll(DIALOGS)].some((dialog) => !dialog.hasAttribute("data-palette"));
}

/**
 * Whether the key of the shortcuts is held: Command on a Mac, where Control
 * and a letter edit text, as Control and K cuts to the end of the line, and
 * Ctrl or the system key elsewhere.
 */
export function commandHeld(event: KeyboardEvent, mac = MAC): boolean {
  return mac ? event.metaKey && !event.ctrlKey : event.ctrlKey || event.metaKey;
}

/**
 * The place a press of Ctrl, or Command, and a key opens, by its id in
 * `PLACES`, or null. Digits count by where they sit, so a keyboard that
 * types them with Shift opens the places too.
 */
export function placeOf(event: KeyboardEvent): string | null {
  if (!commandHeld(event) || event.altKey || event.shiftKey) return null;
  const key = event.code.startsWith("Digit") ? event.code.slice("Digit".length) : event.key;
  return Object.keys(PLACE_KEYS).find((place) => PLACE_KEYS[place] === key) ?? null;
}

/** Whether a press opens the list of shortcuts, with Shift where a keyboard types the slash with it. */
export function opensShortcuts(event: KeyboardEvent): boolean {
  return commandHeld(event) && !event.altKey && event.key === SHORTCUTS_KEY;
}

/**
 * Which way Command and a bracket go through the history on a Mac, as in
 * its browsers, or 0. A bracket counts however the keyboard types it, as
 * many Macs type it with Option, and a held key steps once.
 */
export function historyStepOf(event: KeyboardEvent, mac = MAC): -1 | 0 | 1 {
  if (!mac || event.repeat || !commandHeld(event, mac)) return 0;
  if (event.key === "[") return -1;
  return event.key === "]" ? 1 : 0;
}

/**
 * Which way a key steps through weeks, months or years: back, on, or 0 for
 * any other key, for a modifier that gives it another meaning, and while it
 * is held.
 */
export function stepOf(event: KeyboardEvent): -1 | 0 | 1 {
  // A held key would read a week or a year with every repeat.
  if (event.repeat) return 0;
  if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
    // With a modifier an arrow selects text or goes back in the history.
    if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return 0;
    return event.key === "ArrowLeft" ? -1 : 1;
  }
  if (event.key !== "[" && event.key !== "]") return 0;
  // A bracket counts however the keyboard types it: AltGr reads as Ctrl and
  // Alt on Windows, and a Mac types it with Option on many layouts.
  const altGraph = event.getModifierState?.("AltGraph") ?? false;
  if (!altGraph && (event.ctrlKey || event.metaKey)) return 0;
  return event.key === "[" ? -1 : 1;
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
