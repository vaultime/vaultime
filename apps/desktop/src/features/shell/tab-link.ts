// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { MouseEvent } from "react";
import { useLocation, useNavigate } from "react-router";
import { useHistoryPlace } from "./history";
import { isTabPage, tabOf, tabPlace } from "./tabs";

type Page = { pathname: string; search: string; hash: string };

/** How the shell leads to the page of a tab from `page`, at `here` in the history. */
export type TabMove =
  | { kind: "back"; steps: number }
  | { kind: "top" }
  | { kind: "open"; replace: boolean };

/** Whether opening the page of `to` from `page` takes the place of the page in front. */
function opensInPlace(to: string, page: Page): boolean {
  const current = tabOf(page.pathname);
  return current === to || (isTabPage(page) && current !== "/home");
}

/**
 * Back to the tab's page where the history holds it, to the top on the
 * tab's own page, else opened in place of another tab's page or of a page of
 * its own, so Home stays one step back.
 */
export function tabMove(to: string, page: Page, here: number): TabMove {
  if (tabOf(page.pathname) === to && isTabPage(page)) return { kind: "top" };
  const at = tabPlace(to);
  if (at !== undefined && at < here) return { kind: "back", steps: here - at };
  return { kind: "open", replace: opensInPlace(to, page) };
}

/**
 * How a link goes to the page of a tab, as `tabMove` leads it. It counts as
 * current on the pages opened from the tab, and as the page on the tab's own.
 */
export function useTabLink(to: string, onReselect?: () => void) {
  const location = useLocation();
  const navigate = useNavigate();
  const here = useHistoryPlace();
  const active = tabOf(location.pathname) === to;
  return {
    active,
    ariaCurrent: active ? (location.pathname === to ? ("page" as const) : true) : undefined,
    replace: opensInPlace(to, location),
    onClick: (event: MouseEvent) => {
      const move = tabMove(to, location, here);
      if (move.kind === "open") return;
      event.preventDefault();
      if (move.kind === "back") void navigate(-move.steps);
      else onReselect?.();
    },
  };
}

/** Goes to the page of a tab as its tab does, for the keys that open the tabs' pages. */
export function useGoToTab(onReselect?: () => void) {
  const location = useLocation();
  const navigate = useNavigate();
  const here = useHistoryPlace();
  return (to: string) => {
    const move = tabMove(to, location, here);
    if (move.kind === "back") void navigate(-move.steps);
    else if (move.kind === "top") onReselect?.();
    else void navigate(to, { replace: move.replace });
  };
}
