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

const MORE_CONTRAST_QUERY = "(prefers-contrast: more)";

function moreContrast(): boolean {
  try {
    return window.matchMedia(MORE_CONTRAST_QUERY).matches;
  } catch {
    return false;
  }
}

/**
 * How much contrast the system asks for, from 0 to 1: the level Android
 * tells from version 14 on, or all of it where a system asks for more.
 */
export function contrastLevel(): number {
  const told = Number.parseFloat(document.documentElement.style.getPropertyValue("--os-contrast"));
  const level = Number.isFinite(told) ? told : 0;
  return Math.min(1, Math.max(0, moreContrast() ? 1 : level));
}

function subscribeContrast(onChange: () => void): () => void {
  const unsubscribe = subscribeEnvironment(onChange);
  let query: MediaQueryList | null = null;
  try {
    query = window.matchMedia(MORE_CONTRAST_QUERY);
    query.addEventListener("change", onChange);
  } catch {
    // Without media queries only Android's level counts.
  }
  return () => {
    unsubscribe();
    query?.removeEventListener("change", onChange);
  };
}

export function useContrast(): number {
  return useSyncExternalStore(subscribeContrast, contrastLevel, () => 0);
}

/** Whether the keyboard is up. The page already sits above it. */
export function keyboardUp(): boolean {
  return cssPx("--keyboard") > 0;
}

export function useKeyboardUp(): boolean {
  return useSyncExternalStore(subscribeEnvironment, keyboardUp, () => false);
}
