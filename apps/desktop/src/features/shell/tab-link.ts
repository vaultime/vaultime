// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { MouseEvent } from "react";
import { useLocation, useNavigate } from "react-router";
import { useHistoryPlace } from "./history";
import { isTabPage, tabOf, tabPlace } from "./tabs";

/**
 * How a link goes to the page of a tab: back to it where the history holds
 * it, else in place of another tab's page or of a page of its own, so Home
 * stays one step back. On the tab's own page it scrolls it to the top. It
 * counts as current on the pages opened from the tab, and as the page on the
 * tab's own.
 */
export function useTabLink(to: string, onReselect?: () => void) {
  const location = useLocation();
  const navigate = useNavigate();
  const here = useHistoryPlace();
  const current = tabOf(location.pathname);
  const onTabPage = isTabPage(location);
  const active = current === to;
  return {
    active,
    ariaCurrent: active ? (location.pathname === to ? ("page" as const) : true) : undefined,
    replace: active || (onTabPage && current !== "/home"),
    onClick: (event: MouseEvent) => {
      if (active && onTabPage) {
        event.preventDefault();
        onReselect?.();
        return;
      }
      const at = tabPlace(to);
      if (at !== undefined && at < here) {
        event.preventDefault();
        void navigate(at - here);
      }
    },
  };
}
