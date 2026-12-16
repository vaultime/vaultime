// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { useLocation } from "react-router";
import { JUMP_HOLD_SLACK_PX } from "@/lib/constants";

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
 * Scrolls `target` into view as `options` say and keeps it there while the
 * page still grows, as when pictures read after the page come in above it,
 * until the player scrolls, points, touches or presses a key, the page
 * scrolls in a way the hold did not, as by its scrollbar, or the target
 * goes. Returns what ends the hold.
 */
export function holdInView(target: HTMLElement, options: ScrollIntoViewOptions): () => void {
  const scroller = document.getElementById(PAGE_ID);
  if (!scroller) {
    target.scrollIntoView(options);
    return () => {};
  }
  const page = scroller;
  // Where the hold's last scroll set out from and where it goes, so a
  // scroll between them is the hold's own, on its way or there.
  let from = page.scrollTop;
  let goal = from;
  function place() {
    from = page.scrollTop;
    target.scrollIntoView({ ...options, behavior: "instant" });
    goal = page.scrollTop;
    // A smooth scroll sets out again from where the page stood, now that its goal is known.
    if (options.behavior !== "smooth" || goal === from) return;
    page.scrollTo({ top: from, behavior: "instant" });
    page.scrollTo({ top: goal, behavior: "smooth" });
  }
  function scrolled() {
    const top = page.scrollTop;
    if (top < Math.min(from, goal) - JUMP_HOLD_SLACK_PX || top > Math.max(from, goal) + JUMP_HOLD_SLACK_PX) release();
    // The way left narrows as a smooth scroll goes, so a step back is the player's.
    else from = top;
  }
  const observer = new ResizeObserver(() => {
    if (target.isConnected) place();
    else release();
  });
  function release() {
    observer.disconnect();
    page.removeEventListener("scroll", scrolled);
    for (const move of PLAYER_MOVES) page.removeEventListener(move, release);
  }
  place();
  page.addEventListener("scroll", scrolled, { passive: true });
  for (const move of PLAYER_MOVES) page.addEventListener(move, release, { passive: true });
  for (const part of page.children) observer.observe(part);
  return release;
}

/** Gives the page the focus, before the control that has it goes away. */
export function focusPage() {
  document.getElementById(PAGE_ID)?.focus({ preventScroll: true });
}
