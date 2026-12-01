// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useSyncExternalStore } from "react";

/**
 * What the Android app tells the page about the screen around it, as CSS
 * variables on the root (`PageEnvironment.kt`). It fires this event on the
 * window after each change. A desktop sets none of them.
 */
export const ENVIRONMENT_EVENT = "page-environment";

/** A length the app set on the root, in CSS pixels, or 0 where it set none. */
function cssPx(name: string): number {
  const value = Number.parseFloat(document.documentElement.style.getPropertyValue(name));
  return Number.isFinite(value) ? value : 0;
}

export function subscribeEnvironment(onChange: () => void): () => void {
  window.addEventListener(ENVIRONMENT_EVENT, onChange);
  return () => window.removeEventListener(ENVIRONMENT_EVENT, onChange);
}

/**
 * The size of the page without the keyboard, where the app tells it. The
 * keyboard shrinks the page, which the size of the window then leaves out,
 * so typing never changes the shell.
 */
export function windowSize(): { width: number; height: number } | undefined {
  const width = cssPx("--window-width");
  const height = cssPx("--window-height");
  return width > 0 && height > 0 ? { width, height } : undefined;
}

/** Whether the keyboard is up. The page already sits above it. */
export function keyboardUp(): boolean {
  return cssPx("--keyboard") > 0;
}

export function useKeyboardUp(): boolean {
  return useSyncExternalStore(subscribeEnvironment, keyboardUp, () => false);
}
