// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { useLocation, useNavigationType, type NavigationType } from "react-router";
import { DEMO } from "@/lib/demo";
import { notePlace } from "./tabs";

/** The pages the demo went through, as its router keeps its place to itself. */
const demoPages: string[] = [];
let demoPage = -1;

/** Where the demo is in its pages, followed by the key of each page. */
function demoIndex(key: string, type: NavigationType): number {
  const known = demoPages.indexOf(key);
  if (known >= 0) {
    demoPage = known;
  } else if (type === "REPLACE" && demoPage >= 0) {
    demoPages[demoPage] = key;
  } else {
    demoPages.splice(demoPage + 1);
    demoPages.push(key);
    demoPage = demoPages.length - 1;
  }
  return demoPage;
}

/**
 * Where the page in front is in the history, from the first page of the run:
 * the index the browser router keeps in the history state, or in the demo
 * the place among the pages it went through. Asked again for the same page
 * it changes nothing, so every part of the shell may ask.
 */
export function useHistoryPlace(): number {
  const { key } = useLocation();
  const type = useNavigationType();
  return DEMO ? demoIndex(key, type) : ((window.history.state as { idx?: number } | null)?.idx ?? 0);
}

/** The furthest place forward the history holds, as of the page with this key. */
let reach = { key: "", furthest: 0 };

/** Moves the reach on to the page with `key`, once for each page. */
function reachOf(key: string, type: NavigationType, place: number): number {
  if (reach.key !== key) reach = { key, furthest: type === "PUSH" ? place : Math.max(reach.furthest, place) };
  return reach.furthest;
}

/**
 * How far forward the history reaches: opening a page drops the pages that
 * were ahead, going back or forward keeps them. Asked again for the same page
 * it changes nothing, and the shell asks on every page, so a bar that was
 * away while the window was compact still knows.
 */
export function useFurthestPlace(): number {
  const { key } = useLocation();
  const type = useNavigationType();
  const place = useHistoryPlace();
  return reachOf(key, type, place);
}

/**
 * Notes each page at its place in the history, for the tabs to go back to,
 * and how far forward the history reaches. The shell calls it, as its bars
 * come and go with the window.
 */
export function useTabPlaces() {
  const location = useLocation();
  const place = useHistoryPlace();
  useFurthestPlace();
  useEffect(() => notePlace(location, place), [location, place]);
}
