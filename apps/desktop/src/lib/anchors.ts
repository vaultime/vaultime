// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { useLocation } from "react-router";

/** The anchor of a page section, "Local backups" becomes "local-backups". */
export function anchorOf(title: string): string {
  return title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

/** Smooth scrolling, unless the system asks for less motion. */
export function scrollMotion(): ScrollBehavior {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";
}

/** Scrolls to the section the address names, once the page has drawn it. */
export function useScrollToAnchor(ready: boolean) {
  const { hash } = useLocation();
  useEffect(() => {
    if (!ready || !hash) return;
    document.getElementById(decodeURIComponent(hash.slice(1)))?.scrollIntoView({ block: "start" });
  }, [hash, ready]);
}

/** The id of the page's scroller, which takes the focus from a part that goes. */
export const PAGE_ID = "page";

/** What the player does to move the page on their own, which ends a hold. */
const PLAYER_MOVES = ["wheel", "touchstart", "pointerdown", "keydown"] as const;

/**
 * Keeps `target` where a jump scrolled it while the page still grows, as
 * when pictures read after the page come in above it, until the player
 * scrolls, points, touches or presses a key, or the target goes. Returns
 * what ends the hold.
 */
export function holdInView(target: HTMLElement, options: ScrollIntoViewOptions): () => void {
  const scroller = document.getElementById(PAGE_ID);
  if (!scroller) return () => {};
  const observer = new ResizeObserver(() => {
    if (target.isConnected) target.scrollIntoView(options);
    else release();
  });
  function release() {
    observer.disconnect();
    for (const move of PLAYER_MOVES) scroller?.removeEventListener(move, release);
  }
  for (const move of PLAYER_MOVES) scroller.addEventListener(move, release, { passive: true });
  for (const part of scroller.children) observer.observe(part);
  return release;
}

/** Gives the page the focus, before the control that has it goes away. */
export function focusPage() {
  document.getElementById(PAGE_ID)?.focus({ preventScroll: true });
}
