// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { NavigationType, useLocation, useNavigationType } from "react-router";
import { SCROLL_RESTORE_MS } from "@/lib/constants";
import { otherDialogOpen } from "@/lib/found-games";

/** Where each page of the history was scrolled to, by its key. */
const places = new Map<string, number>();

/**
 * Every page shares one scroller, so a new page starts at its top, back and
 * forward return to where a page was left, and a link to a part of a page
 * and a dialog opened over it keep the place. It sits before the page, so
 * its effect runs before one a page scrolls with.
 */
export function ScrollPlaces({ scroller }: { scroller: RefObject<HTMLElement | null> }) {
  const { key, pathname, search, hash } = useLocation();
  const navigationType = useNavigationType();
  const shown = useRef({ pathname, search });
  // The page in front, set before the scroll of a new page, as effects run
  // late after a navigation and the scroll would count for the page left.
  const inFront = useRef(key);

  useEffect(() => {
    const area = scroller.current;
    if (!area) return;
    const note = () => places.set(inFront.current, area.scrollTop);
    area.addEventListener("scroll", note, { passive: true });
    return () => area.removeEventListener("scroll", note);
  }, [scroller]);

  useLayoutEffect(() => {
    inFront.current = key;
    const before = shown.current;
    shown.current = { pathname, search };
    const samePage = before.pathname === pathname;
    const dialog = samePage && [before.search, search].some((each) => otherDialogOpen(new URLSearchParams(each), false));
    const area = scroller.current;
    if (!area || hash || dialog || (samePage && navigationType === NavigationType.Replace)) return;
    const left = navigationType === NavigationType.Pop ? (places.get(key) ?? 0) : 0;
    // The page may still grow to where it was left, as its parts come in.
    const until = performance.now() + SCROLL_RESTORE_MS;
    let frame = 0;
    const restore = () => {
      area.scrollTo({ top: left });
      if (Math.abs(area.scrollTop - left) > 1 && performance.now() < until) frame = requestAnimationFrame(restore);
    };
    restore();
    return () => cancelAnimationFrame(frame);
  }, [key, pathname, search, hash, navigationType, scroller]);
  return null;
}
