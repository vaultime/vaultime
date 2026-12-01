// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ComponentType } from "react";
import { Link, useLocation, useNavigate } from "react-router";
import { useKeyboardUp } from "@/lib/page-environment";
import { cn } from "@/lib/utils";
import { useHistoryPlace } from "./history";
import { PLACES, TABS } from "./pages";
import { isTabPage, tabOf, tabPlace } from "./tabs";

/**
 * The tabs at the foot of the compact shell. A tab goes back to its page
 * where the history holds it, else opens it in place of another tab's page
 * or of a page of its own, so Home stays one step back. The tab of the page
 * in front scrolls it back to its top. While the keyboard is up the tabs
 * give their room to what the player types.
 */
export function TabBar({ onReselect }: { onReselect: () => void }) {
  const location = useLocation();
  const navigate = useNavigate();
  const here = useHistoryPlace();
  const typing = useKeyboardUp();
  const current = tabOf(location.pathname);
  const onTabPage = isTabPage(location);

  if (typing) return null;
  return (
    <nav
      aria-label="Main"
      className="@container flex shrink-0 border-t border-rule bg-window pb-[var(--inset-bottom,0px)]"
    >
      {TABS.map(({ place, label }) => {
        const tab = PLACES.find((each) => each.id === place);
        if (!tab) return null;
        const Icon = tab.icon;
        const active = current === tab.to;
        return (
          <Link
            key={place}
            to={tab.to}
            replace={active || (onTabPage && current !== "/home")}
            aria-current={active ? "page" : undefined}
            onClick={(event) => {
              if (active && onTabPage) {
                event.preventDefault();
                onReselect();
                return;
              }
              const at = tabPlace(tab.to);
              if (at !== undefined && at < here) {
                event.preventDefault();
                void navigate(at - here);
              }
            }}
            // Four labels share the bar, so at a phone's largest text on its smallest
            // screen a label shrinks to its quarter, Journal taking 3.5em, rather than being cut.
            className="group flex min-h-16 min-w-0 flex-1 flex-col items-center justify-center gap-1 py-2 text-[max(var(--text-fine),min(var(--text-meta),6.8cqw))] font-medium text-soft focus-visible:outline-none"
          >
            <TabFace icon={Icon} label={label} active={active} />
          </Link>
        );
      })}
    </nav>
  );
}

/** A place of the tabs as a tab or the narrow rail shows it: its icon in a pill, which lights while it is open, over its label. */
export function TabFace({
  icon: Icon,
  label,
  active,
}: {
  icon: ComponentType<{ className?: string; strokeWidth?: number }>;
  label: string;
  active: boolean;
}) {
  return (
    <>
      <span
        className={cn(
          "flex h-8 w-14 items-center justify-center rounded-full transition-colors group-focus-visible:ring-2 group-focus-visible:ring-accent/60",
          active ? "bg-accent/18 text-accent" : "group-hover:bg-glint/6",
        )}
      >
        <Icon className="size-5" strokeWidth={1.75} />
      </span>
      <span data-layout-whole className={cn("max-w-full truncate", active && "text-text")}>
        {label}
      </span>
    </>
  );
}
