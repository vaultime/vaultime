// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { PLACES, TABS } from "./places";

/** The tab a page belongs to: its own, or the tab of the pages it opens from. */
export function tabOf(pathname: string): string | null {
  const tab = TABS.map((each) => PLACES.find((place) => place.id === each.place)).find(
    (place) => place && (pathname === place.to || pathname.startsWith(`${place.to}/`)),
  );
  return tab?.to ?? null;
}

/** Whether a page is the first page of a tab, rather than one opened from it. */
export function isTabRoot(pathname: string): boolean {
  return tabOf(pathname) === pathname;
}

/** Whether a page is a tab's own page as the tab opens it, without a filter or a place in it. */
export function isTabPage({ pathname, search, hash }: { pathname: string; search: string; hash: string }): boolean {
  return isTabRoot(pathname) && !search && !hash;
}

/** Where Up leads from a page opened from a tab, when the history holds nothing before it. */
export function parentOf(pathname: string): string {
  const tab = tabOf(pathname);
  if (tab && tab !== pathname) return tab;
  if (pathname === "/cloud") return "/settings";
  return "/home";
}

/** Where in the history each tab's page is, at or behind the page in front. */
const tabPlaces = new Map<string, number>();

/**
 * Notes the page in front at its place in the history and forgets the places
 * at and ahead of it, which a new page there may have replaced and which the
 * history reaches again only step by step. So every place noted behind the
 * page in front still holds its tab's page.
 */
export function notePlace(location: { pathname: string; search: string; hash: string }, place: number) {
  for (const [tab, at] of tabPlaces) if (at >= place) tabPlaces.delete(tab);
  if (isTabPage(location)) tabPlaces.set(location.pathname, place);
}

/** Where a tab's page is in the history, while the history holds it. */
export function tabPlace(tab: string): number | undefined {
  return tabPlaces.get(tab);
}
