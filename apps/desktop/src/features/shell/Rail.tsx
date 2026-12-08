// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useRef, type ReactNode } from "react";
import { Link, NavLink, useLocation } from "react-router";
import { Plus } from "lucide-react";
import { LauncherMark } from "@/components/brand/LauncherMark";
import { Logo } from "@/components/brand/Logo";
import { Cover } from "@/components/media/Cover";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { LastPlayed } from "@/features/library/components/LastPlayed";
import { useLibrary, usePlaying, useTrackedGameId } from "@/features/library/library-context";
import { useSeenGamesCount } from "@/features/library/use-seen-games";
import { ReadStatusLine } from "@/features/phone/ReadStatus";
import { RAIL_RECENT_GAMES } from "@/lib/constants";
import { launcherCounts, launcherTitle } from "@/lib/launchers";
import { PHONE } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { plural, runningName } from "@/lib/words";
import { PLACES, TABS } from "./places";
import { useRowsThatFit } from "./rail-fit";
import { useTabLink } from "./tab-link";

// As tall as a touch on a touch screen, so a row's touches never reach the row above.
const ROW =
  "flex items-center gap-2.5 rounded-[7px] px-2 text-ui font-medium transition-colors focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none pointer-coarse:min-h-12";
const ROW_IDLE = "text-soft hover:bg-glint/5 hover:text-text";
const ROW_ON = "bg-glint/8 text-text";

const PAGE_ICON = "size-[17px]";
/** Filled marks look bigger than outlined icons of the same size. */
const MARK_ICON = "size-[15px]";

/** The pages, the library by launcher and the games played last, on the left of every page. */
export function Rail({ onReselect }: { onReselect?: () => void }) {
  const { games, visible: summaries } = useLibrary();
  const seenGames = useSeenGamesCount();
  const playing = usePlaying();
  const trackedGameId = useTrackedGameId();
  const current = trackedGameId ? (games.find((game) => game.id === trackedGameId) ?? null) : null;
  const { enabled: cloudEnabled } = useCloudSession();
  const location = useLocation();
  // The library comes most recently played first.
  const recent = summaries.filter((summary) => summary.lastPlayedAt).slice(0, RAIL_RECENT_GAMES);
  const area = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const block = useRef<HTMLDivElement>(null);
  // As many as fit whole, so the rail never scrolls to them or cuts one.
  const fit = useRowsThatFit(area, content, block, recent.length);
  const fitting = recent.slice(0, fit.rows);
  const launchers = launcherCounts(summaries);
  const inLibrary = location.pathname === "/library";
  const query = new URLSearchParams(location.search);
  const showingFavorites = inLibrary && query.get("favorites") === "1";
  const shownLauncher = inLibrary && !showingFavorites ? query.get("launcher") : null;
  // The count and the open state of each view of the library.
  const views: Record<string, { count: number; active: boolean }> = {
    "page-library": { count: summaries.length, active: inLibrary && !shownLauncher && !showingFavorites },
    "page-favorites": { count: summaries.filter((summary) => summary.favorite).length, active: showingFavorites },
  };

  return (
    <nav aria-label="Main" className="panel flex min-h-0 flex-col px-2.5 pt-3 pb-2">
      <Logo className="h-9 px-2" />

      <div className="mt-2 flex flex-col gap-px">
        {PLACES.filter((each) => each.rail === "top").map(({ id, to, label, icon: Icon }) => (
          <RailLink
            key={id}
            to={to}
            tab={isTab(id)}
            onReselect={onReselect}
            icon={<Icon className={PAGE_ICON} strokeWidth={1.75} />}
            active={location.pathname.startsWith(to)}
            className="min-h-[34px] text-nav"
          >
            {label}
          </RailLink>
        ))}
      </div>

      <RailRule />
      {/* Holds only whole rows, so it scrolls only where the library alone is taller than a short window, and fades out at the foot then. */}
      {/* It never scrolls sideways, though the box a small link lays over its edge to take a touch reaches past it. */}
      <div
        ref={area}
        data-rail-area
        className={cn(
          "no-scrollbar -mx-1 flex min-h-0 flex-1 flex-col overflow-x-hidden overflow-y-auto px-1",
          fit.overflows && "[mask-image:linear-gradient(to_bottom,black_calc(100%_-_18px),transparent)]",
        )}
      >
        <div ref={content} data-rail-content className="flex shrink-0 flex-col pb-3">
          <RailLabel
            action={
              <Link
                to="/library?discover=1"
                aria-label={seenGames > 0 ? `Discover games, ${plural(seenGames, "game")} seen running` : "Discover games"}
                title={seenGames > 0 ? `Discover games, ${plural(seenGames, "game")} seen running` : "Discover games"}
                className="relative flex size-6 items-center justify-center rounded-md text-faint transition-colors hover:bg-glint/5 hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none pointer-coarse:size-12"
              >
                <Plus className="size-4" strokeWidth={1.8} />
                {seenGames > 0 && <span aria-hidden="true" className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent" />}
              </Link>
            }
          >
            Library
          </RailLabel>
          <div className="flex flex-col gap-px">
            {PLACES.filter((each) => each.rail === "library").map(({ id, to, label, icon: Icon }) => (
              <RailLink
                key={id}
                to={to}
                tab={isTab(id)}
              onReselect={onReselect}
                icon={<Icon className={PAGE_ICON} strokeWidth={1.75} />}
                count={views[id]?.count}
                active={views[id]?.active ?? false}
              >
                {label}
              </RailLink>
            ))}
            {launchers.map(({ launcher, count }) => (
              <RailLink
                key={launcher}
                to={`/library?launcher=${encodeURIComponent(launcher)}`}
                icon={<LauncherMark launcher={launcher} className={MARK_ICON} />}
                count={count}
                active={shownLauncher === launcher}
              >
                {launcherTitle(launcher)}
              </RailLink>
            ))}
          </div>

          {/* The label shows only with a row under it. */}
          {fitting.length > 0 && (
            <div ref={block} data-rail-recent className="flex flex-col">
              <RailRule />
              <RailLabel>Recently played</RailLabel>
              <ul className="flex flex-col gap-px">
                {fitting.map(({ game, cover, lastPlayedAt }) => (
                  <li key={game.id}>
                    <NavLink
                      to={`/library/${game.id}`}
                      className={({ isActive }) => cn(ROW, "min-h-11 font-normal", isActive ? ROW_ON : ROW_IDLE)}
                    >
                      <Cover
                        title={game.title}
                        src={cover}
                        variant="tile"
                        className="h-[38px] w-7 rounded-[4px] text-sm"
                      />
                      <span className="flex min-w-0 flex-col leading-[1.3]">
                        <span className="truncate font-medium">{game.title}</span>
                        {playing.has(game.id) ? (
                          <span className="truncate text-xs text-accent-hover">Playing now</span>
                        ) : (
                          <span className="truncate text-xs text-faint">
                            <LastPlayed at={lastPlayedAt} />
                          </span>
                        )}
                      </span>
                    </NavLink>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      </div>

      <div className="mt-auto flex items-center gap-0.5 border-t border-rule pt-2 pl-2 text-xs text-faint">
        <span
          aria-hidden="true"
          className={cn(
            "mr-2 size-[7px] shrink-0 rounded-full",
            current ? "bg-accent ring-3 ring-accent/20" : "bg-faint/70 ring-3 ring-faint/15",
          )}
        />
        {/* A phone sees no game run and counts play from its usage history instead. */}
        {PHONE ? (
          <ReadStatusLine />
        ) : (
          <span className="min-w-0 flex-1 truncate">{current ? `Tracking ${runningName(current)}` : "Watching for games"}</span>
        )}
        {PLACES.filter((each) => each.rail === "foot" && (cloudEnabled || !each.cloud)).map(
          ({ id, to, label, title, icon: Icon }) => (
            <FootLink key={id} to={to} label={title ?? label}>
              <Icon className="size-4" strokeWidth={1.7} />
            </FootLink>
          ),
        )}
      </div>
    </nav>
  );
}

/**
 * Whether a place is one of the tabs, which a phone's rail leads to as its
 * tabs do, so its back goes the same way in every shell. A desktop's rail
 * keeps every step for its back and forward buttons.
 */
const isTab = (id: string) => PHONE && TABS.some((tab) => tab.place === id);

function RailLink({
  to,
  tab = false,
  onReselect,
  icon,
  count,
  active,
  className,
  children,
}: {
  to: string;
  /** Leads to its page as a tab does. */
  tab?: boolean;
  /** Scrolls the page of its tab to the top, when it is in front. */
  onReselect?: () => void;
  /** Drawn in the current color, which follows the row. */
  icon: ReactNode;
  count?: number;
  /** Whether the row's page is open. NavLink would match the path alone, so every library row would count. */
  active: boolean;
  className?: string;
  children: ReactNode;
}) {
  const asTab = useTabLink(to, onReselect);
  return (
    <Link
      to={to}
      replace={tab && asTab.replace}
      onClick={tab ? asTab.onClick : undefined}
      aria-current={active ? "page" : undefined}
      className={cn(ROW, "group min-h-8", active ? ROW_ON : ROW_IDLE, className)}
    >
      <span
        aria-hidden="true"
        className={cn(
          "flex size-[17px] shrink-0 items-center justify-center transition-colors group-hover:text-text",
          active ? "text-text" : "text-faint",
        )}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {count !== undefined && <span className="text-meta font-normal text-faint tabular-nums">{count}</span>}
    </Link>
  );
}

function RailLabel({ action, children }: { action?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex min-h-[26px] shrink-0 items-center justify-between pr-1 pl-2 text-meta font-medium text-faint">
      {children}
      {action}
    </div>
  );
}

function RailRule() {
  return <div aria-hidden="true" className="mx-2 my-2.5 h-px shrink-0 bg-rule" />;
}

function FootLink({ to, label, children }: { to: string; label: string; children: ReactNode }) {
  return (
    <NavLink
      to={to}
      aria-label={label}
      title={label}
      className={({ isActive }) =>
        cn(
          "flex size-7 shrink-0 items-center justify-center rounded-[7px] transition-colors focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none pointer-coarse:size-12",
          isActive ? "bg-glint/8 text-text" : "text-faint hover:bg-glint/5 hover:text-text",
        )
      }
    >
      {children}
    </NavLink>
  );
}
