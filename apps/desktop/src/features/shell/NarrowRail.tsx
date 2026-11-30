// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Link, NavLink, useLocation } from "react-router";
import { LogoMark } from "@/components/brand/Logo";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { cn } from "@/lib/utils";
import { PLACES, TABS } from "./pages";
import { TabFace } from "./TabBar";
import { tabOf } from "./tabs";

/**
 * The rail of a medium window, as Material draws one: the places of the
 * tabs, each icon over its label, and Cloud and Settings at its foot. It
 * grows with its labels, so a large text size never cuts one.
 */
export function NarrowRail() {
  const location = useLocation();
  const current = tabOf(location.pathname);
  const { enabled: cloudEnabled } = useCloudSession();
  return (
    <nav aria-label="Main" className="panel flex min-h-0 min-w-20 flex-col items-center px-1 pt-4 pb-2">
      <LogoMark className="size-7 shrink-0 text-accent" pivotClassName="fill-text" />
      <div className="mt-5 flex w-full flex-col gap-1">
        {TABS.map(({ place, label }) => {
          const tab = PLACES.find((each) => each.id === place);
          if (!tab) return null;
          const active = current === tab.to;
          return (
            <Link
              key={place}
              to={tab.to}
              aria-current={active ? "page" : undefined}
              className="group flex min-h-14 flex-col items-center justify-center gap-1 px-1 py-1 text-meta font-medium whitespace-nowrap text-soft focus-visible:outline-none"
            >
              <TabFace icon={tab.icon} label={label} active={active} />
            </Link>
          );
        })}
      </div>
      <div className="mt-auto flex flex-col items-center gap-1 border-t border-rule pt-2">
        {PLACES.filter((each) => each.rail === "foot" && (cloudEnabled || !each.cloud)).map(
          ({ id, to, label, title, icon: Icon }) => (
            <NavLink
              key={id}
              to={to}
              aria-label={title ?? label}
              title={title ?? label}
              className={({ isActive }) =>
                cn(
                  "flex size-12 items-center justify-center rounded-full transition-colors focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none",
                  isActive ? "bg-glint/8 text-text" : "text-faint hover:bg-glint/5 hover:text-text",
                )
              }
            >
              <Icon className="size-5" strokeWidth={1.7} />
            </NavLink>
          ),
        )}
      </div>
    </nav>
  );
}
