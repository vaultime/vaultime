// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { memo, useEffect, useMemo, useRef, useState } from "react";
import { Link } from "react-router";
import {
  ArrowDownUp,
  Check,
  ChevronDown,
  Heart,
  HeartOff,
  MoreHorizontal,
  Pencil,
  Plus,
  Rows3,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { LauncherMark } from "@/components/brand/LauncherMark";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { GameStatusIcon } from "@/components/status/GameStatusIcon";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { LastPlayed } from "@/features/library/components/LastPlayed";
import { useLibrary, useMinute, type GameSummary } from "@/features/library/library-context";
import { useSettings } from "@/features/settings/settings-context";
import { MINUTE_MS, TRUST_BADGE_RECENT_DAYS } from "@/lib/constants";
import { onFind } from "@/lib/find";
import { GAME_GROUPS, groupGames, type GameGroup } from "@/lib/game-groups";
import { STAND_IN_HINT, isStandIn } from "@/lib/game-metadata";
import { GAME_SORTS, sortGames, type GameSort } from "@/lib/game-sort";
import { GAME_STATUS_LABELS, GAME_STATUSES } from "@/lib/game-status";
import { launcherKey, launcherTitle, launcherWhere } from "@/lib/launchers";
import { CAN, DEVICE, PHONE } from "@/lib/platform";
import { launcherPlaytime } from "@/lib/sentences";
import { matchesGame } from "@/lib/search";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { Game, GameStatus, LauncherPlay } from "@/lib/types";
import { formatHoursShort } from "@/lib/time";
import { scrollMotion } from "@/lib/anchors";
import { cn, describeError, logFailure } from "@/lib/utils";
import { plural } from "@/lib/words";

/** Every game, the favorites or the games of one launcher, as covers, with sorting and the ways to add more. */
export function GameGrid({
  summaries,
  launcher,
  favorites,
  playing,
  onDiscover,
  onAdd,
  onEdit,
  onDelete,
}: {
  summaries: GameSummary[];
  /** The launcher whose games these are, null for all games. */
  launcher: string | null;
  /** Whether these are the favorites. */
  favorites: boolean;
  playing: ReadonlySet<string>;
  onDiscover: () => void;
  onAdd: () => void;
  onEdit: (game: Game) => void;
  onDelete: (game: Game) => void;
}) {
  const { get, save } = useSettings();
  const [sort, setSort] = useState(() => get(SETTINGS.librarySort));
  const [group, setGroup] = useState(() => get(SETTINGS.libraryGroup));
  const { links, devices, thisDeviceId, setFavorite } = useLibrary();
  const minute = useMinute();
  const [filter, setFilter] = useState<GameStatus | "all">("all");
  const [query, setQuery] = useState("");
  const section = useRef<HTMLElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const statuses = GAME_STATUSES.filter((status) => summaries.some((summary) => summary.status === status));
  const countOf = (key: GameStatus | "all") =>
    key === "all" ? summaries.length : summaries.filter((summary) => summary.status === key).length;
  const shownFilter = filter !== "all" && statuses.includes(filter) ? filter : "all";

  const sorted = useMemo(() => {
    const filtered = summaries.filter(
      (summary) =>
        (shownFilter === "all" || summary.status === shownFilter) &&
        matchesGame(summary.game.title, summary.otherTitles, query),
    );
    return sortGames(filtered, sort);
  }, [summaries, sort, shownFilter, query]);
  // One launcher's games all fall under it, and with one PC all games are this PC's.
  const groupings = (Object.keys(GAME_GROUPS) as GameGroup[]).filter(
    (option) => (option !== "launcher" || !launcher) && (option !== "pc" || devices.length > 1),
  );
  const shownGroup = groupings.includes(group) ? group : "none";
  const groups = useMemo(
    () => groupGames(sorted, shownGroup, { now: minute * MINUTE_MS, links, devices, thisDeviceId }),
    [sorted, shownGroup, minute, links, devices, thisDeviceId],
  );

  function changeSort(next: GameSort) {
    setSort(next);
    save(SETTINGS.librarySort, next).catch(logFailure("saving the sort of All games"));
  }

  function changeGroup(next: GameGroup) {
    setGroup(next);
    save(SETTINGS.libraryGroup, next).catch(logFailure("saving the groups of All games"));
  }

  useEffect(
    () =>
      onFind(() => {
        section.current?.scrollIntoView({ block: "start", behavior: scrollMotion() });
        search.current?.focus({ preventScroll: true });
        search.current?.select();
      }),
    [],
  );

  return (
    <section
      ref={section}
      id="all-games"
      aria-labelledby="all-games-title"
      className="scroll-mt-6 px-(--gutter) pt-6"
    >
      <div className="flex flex-wrap items-end justify-between gap-4">
        {/* Takes nearly all the room left on a line it shares with the tools, which on a line of
            their own take all of it, the search growing, so they reach the right edge as the menus below do. */}
        <div className="flex flex-[1000_1_auto] items-baseline gap-3">
          {launcher && <LauncherMark launcher={launcher} className="size-[22px] shrink-0 self-center text-soft" />}
          {favorites && <Heart className="size-[22px] shrink-0 self-center text-soft" fill="currentColor" strokeWidth={0} />}
          <h1 id="all-games-title" className="font-display text-title leading-[1.1]">
            {favorites ? "Favorites" : launcher ? launcherTitle(launcher) : "All games"}
          </h1>
          <span className="text-sm text-faint tabular-nums">{sorted.length}</span>
        </div>
        <div className="flex flex-auto flex-wrap items-center justify-end gap-2">
          <div className="relative min-w-0 flex-[1_1_calc(200px*var(--body-growth))]">
            <Search
              aria-hidden="true"
              className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-faint"
              strokeWidth={1.8}
            />
            <input
              ref={search}
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape" && query) {
                  event.stopPropagation();
                  setQuery("");
                }
              }}
              placeholder="Find a game"
              aria-label="Find a game"
              className="h-[34px] w-full rounded-lg border border-hairline pointer-coarse:h-12 bg-transparent pr-8 pl-8 text-ui text-text transition-colors outline-none placeholder:text-faint focus-visible:border-accent focus-visible:ring-2 focus-visible:ring-accent/30 [&::-webkit-search-cancel-button]:hidden"
            />
            {query && (
              <button
                type="button"
                onClick={() => {
                  setQuery("");
                  search.current?.focus();
                }}
                aria-label="Clear"
                className="absolute top-1/2 right-2 flex size-5 -translate-y-1/2 items-center justify-center rounded-full text-faint hover:text-text"
              >
                <X className="size-3.5" strokeWidth={1.8} />
              </button>
            )}
          </div>
          {/* As tall as the field beside them, which a touch screen makes 48px. */}
          <Button variant="outline" className="pointer-coarse:h-12" onClick={onDiscover}>
            <Search className="size-4" strokeWidth={1.8} />
            Discover
          </Button>
          {CAN.useFiles && (
            <Button className="pointer-coarse:h-12" onClick={onAdd}>
              <Plus className="size-4" strokeWidth={1.8} />
              Add a game
            </Button>
          )}
        </div>
      </div>
      {launcher && <LauncherSentence summaries={summaries} launcher={launcher} />}
      <div className="mt-5 flex flex-wrap items-center justify-between gap-3">
        {statuses.length > 0 && (
          <div
            className="strip"
            data-layout-allow="sideways-scroll -- the statuses scroll as a strip where they do not fit"
          >
            <div role="group" aria-label="Show games by status" className="segmented">
              {(["all", ...statuses] as const).map((key) => (
                <button
                  key={key}
                  type="button"
                  aria-pressed={shownFilter === key}
                  onClick={() => setFilter(key)}
                  className="segment"
                >
                  {key !== "all" && <GameStatusIcon status={key} className="size-3" />}
                  {key === "all" ? "All" : GAME_STATUS_LABELS[key]}
                  <span
                    className={cn(
                      "text-meta font-normal tabular-nums",
                      shownFilter === key ? "text-soft" : "text-faint",
                    )}
                  >
                    {countOf(key)}
                  </span>
                </button>
              ))}
            </div>
          </div>
        )}
        <div className="ml-auto flex items-center gap-2">
          <DropdownMenu>
            <DropdownMenuTrigger
              aria-label={`Group games, now ${shownGroup === "none" ? "not grouped" : `by ${GAME_GROUPS[shownGroup].toLowerCase()}`}`}
              className="flex h-[34px] items-center gap-1.5 rounded-lg px-3 text-control text-soft ring-1 ring-hairline transition-colors ring-inset hover:bg-glint/5 focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none data-popup-open:bg-glint/5"
            >
              <Rows3 className="size-3.5 text-faint" strokeWidth={1.8} />
              <span className={cn("font-medium", shownGroup === "none" ? "text-soft" : "text-text")}>
                {shownGroup === "none" ? "Group" : GAME_GROUPS[shownGroup]}
              </span>
              <ChevronDown className="size-3.5 text-faint" strokeWidth={1.8} />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-auto min-w-40">
              {groupings.map((option) => (
                <DropdownMenuItem key={option} onClick={() => changeGroup(option)}>
                  {option === "none" ? "No groups" : GAME_GROUPS[option]}
                  {option === shownGroup && <Check className="ml-auto size-4 text-accent" />}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
          <DropdownMenu>
            <DropdownMenuTrigger
              aria-label={`Sort games, now ${GAME_SORTS[sort]}`}
              className="flex h-[34px] items-center gap-1.5 rounded-lg px-3 text-control text-soft ring-1 ring-hairline transition-colors ring-inset hover:bg-glint/5 focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none data-popup-open:bg-glint/5"
            >
              <ArrowDownUp className="size-3.5 text-faint" strokeWidth={1.8} />
              <span className="font-medium text-text">{GAME_SORTS[sort]}</span>
              <ChevronDown className="size-3.5 text-faint" strokeWidth={1.8} />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-auto min-w-40">
              {(Object.keys(GAME_SORTS) as GameSort[]).map((option) => (
                <DropdownMenuItem key={option} onClick={() => changeSort(option)}>
                  {GAME_SORTS[option]}
                  {option === sort && <Check className="ml-auto size-4 text-accent" />}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>
      {summaries.length === 0 && (
        <p className="mt-6 max-w-[56ch] text-sm text-faint">
          {favorites
            ? "No favorites yet. The heart on a game's page or in the menu of its cover makes it one."
            : PHONE
              ? `No games yet. Pick your games among the apps on this ${DEVICE}.`
              : "No games yet. Discover the games your launchers installed, or add any game by hand."}
        </p>
      )}
      {sorted.length === 0 && query && (
        <p className="mt-6 text-sm text-faint">No game matches "{query.trim()}".</p>
      )}
      {groups.map(({ key, title, games }, index) => (
        <div key={key} className={title ? (index === 0 ? "mt-7" : "mt-10") : undefined}>
          {title && (
            <h2 className="flex items-baseline gap-2.5 font-display text-lg">
              {shownGroup === "launcher" && (
                <LauncherMark launcher={key} className="size-4 shrink-0 self-center text-soft" />
              )}
              {title}
              <span className="font-sans text-ui font-normal text-faint tabular-nums">{games.length}</span>
            </h2>
          )}
          <ul className={cn("grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-x-5 gap-y-7", title ? "mt-4" : "mt-6")}>
            {games.map((summary) => (
              <GameTile
                key={summary.game.id}
                summary={summary}
                playing={playing.has(summary.game.id)}
                onFavorite={setFavorite}
                onEdit={onEdit}
                onDelete={onDelete}
              />
            ))}
          </ul>
        </div>
      ))}
    </section>
  );
}

/** How long the games shown played through `launcher`, read again when the library changes. */
function LauncherSentence({ summaries, launcher }: { summaries: GameSummary[]; launcher: string }) {
  const { sessions } = useLibrary();
  const [read, setRead] = useState<{ parts: LauncherPlay[] } | { error: string } | null>(null);
  useEffect(() => {
    let cancelled = false;
    api.getLauncherPlay().then(
      (parts) => {
        if (!cancelled) setRead({ parts });
      },
      (error: unknown) => {
        if (!cancelled) setRead({ error: describeError(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [sessions]);
  if (!read) return null;
  return (
    <p className="mt-2 max-w-[600px] font-prose text-lead leading-[1.45] text-soft">
      {"error" in read ? (
        `Your time ${launcherWhere(launcher)} could not be read: ${read.error}`
      ) : (
        <PhraseText phrase={launcherSentence(summaries, launcher, read.parts)} />
      )}
    </p>
  );
}

/**
 * The time the games shown played through `launcher`, their parts of the
 * launchers' parts, so games side by side count once, and the game with the
 * largest part, with the time the launcher counted before Vaultime apart.
 */
function launcherSentence(summaries: GameSummary[], launcher: string, parts: LauncherPlay[]) {
  const titles = new Map(summaries.map((summary) => [summary.game.id, summary.game.title]));
  const byGame = new Map<string, number>();
  for (const play of parts) {
    if (launcherKey(play.launcher) !== launcher) continue;
    for (const game of play.games) {
      if (titles.has(game.game_id)) byGame.set(game.game_id, (byGame.get(game.game_id) ?? 0) + game.runtime_ms);
    }
  }
  let trackedMs = 0;
  let top: { title: string; ms: number } | null = null;
  for (const [gameId, ms] of byGame) {
    trackedMs += ms;
    if (ms > 0 && (!top || ms > top.ms)) top = { title: titles.get(gameId) ?? "", ms };
  }
  let earlierMs = 0;
  for (const summary of summaries) {
    if (summary.earlier?.source === launcher) earlierMs += summary.earlier.earlier_ms;
  }
  return launcherPlaytime(launcherWhere(launcher), trackedMs, top, { launcher: launcherTitle(launcher), ms: earlierMs });
}

// Its props stay the same across the grid's minute tick and a running game's minute read, so a tile draws
// again only for its own change. It reads no context of the library, whose every change would draw it.
const GameTile = memo(function GameTile({
  summary,
  playing,
  onFavorite,
  onEdit,
  onDelete,
}: {
  summary: GameSummary;
  playing: boolean;
  onFavorite: (gameId: string, favorite: boolean) => Promise<void>;
  onEdit: (game: Game) => void;
  onDelete: (game: Game) => void;
}) {
  const { game, cover, totalMs, lastPlayedAt, recentSuspiciousCount, status, favorite } = summary;
  // A stored Recovered waits for the check, which may find the session Suspicious.
  const recentRecoveredCount = summary.checking ? 0 : summary.recentRecoveredCount;
  const standIn = isStandIn(game);
  const trustBadge = recentSuspiciousCount > 0 || recentRecoveredCount > 0;

  return (
    <li className="group relative">
      <Link
        to={`/library/${game.id}`}
        className="flex flex-col gap-2.5 rounded-md focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:ring-offset-4 focus-visible:ring-offset-ink focus-visible:outline-none"
      >
        <span className="relative transition-transform duration-300 group-hover:-translate-y-1">
          <Cover
            title={game.title}
            src={cover}
            variant="card"
            className={cn(
              "aspect-[3/4] w-full p-3.5 text-2xl",
              playing && "ring-2 ring-accent ring-offset-2 ring-offset-ink",
            )}
          />
          {(trustBadge || standIn) && (
            <span
              className="absolute top-3 left-3 flex flex-col items-start gap-1.5"
              data-layout-allow="near-miss -- the marks sit on the cover, and a line of the tile above that lines up with them does so by chance"
            >
              {trustBadge && (
                <Badge
                  variant={recentSuspiciousCount > 0 ? "amber" : "sky"}
                  className="bg-ink/85"
                  title={
                    recentSuspiciousCount > 0
                      ? `${plural(recentSuspiciousCount, "session")} with a clock jump or a record changed outside Vaultime in the last ${TRUST_BADGE_RECENT_DAYS} days`
                      : `${plural(recentRecoveredCount, "session")} rebuilt after an unclean exit in the last ${TRUST_BADGE_RECENT_DAYS} days`
                  }
                >
                  {recentSuspiciousCount > 0 ? "Suspicious" : "Recovered"}
                </Badge>
              )}
              {standIn && (
                <Badge variant="outline" className="bg-ink/85" title={STAND_IN_HINT}>
                  Stand-in
                </Badge>
              )}
            </span>
          )}
        </span>
        {/* A touch screen shows the options beside these lines, off the cover's art. */}
        <span className="flex min-w-0 flex-col gap-0.5 pointer-coarse:pr-10">
          <span className="truncate text-sm text-text">{game.title}</span>
          <span className="flex items-center gap-1.5 truncate text-xs text-faint">
            {favorite && (
              <span title="Favorite" className="flex shrink-0 items-center text-soft">
                <Heart className="size-3" fill="currentColor" strokeWidth={0} />
                <span className="sr-only">Favorite</span>
              </span>
            )}
            {status && (
              <span title={GAME_STATUS_LABELS[status]} className="flex shrink-0 items-center">
                <GameStatusIcon status={status} className="size-3" />
                <span className="sr-only">{GAME_STATUS_LABELS[status]}</span>
              </span>
            )}
            {playing ? (
              <>
                <span className="size-1.5 rounded-full bg-accent" />
                <span className="text-accent">Playing now</span>
              </>
            ) : totalMs > 0 || lastPlayedAt ? (
              // On a launcher's view the hours are only that launcher's, so a game played
              // through another copy still says when.
              <>
                {totalMs > 0 && <span className="tabular-nums">{formatHoursShort(totalMs)}</span>}
                {totalMs > 0 && lastPlayedAt && <span aria-hidden="true">·</span>}
                {lastPlayedAt && (
                  <span className="truncate">
                    <LastPlayed at={lastPlayedAt} />
                  </span>
                )}
              </>
            ) : (
              "Not played yet"
            )}
          </span>
        </span>
      </Link>

      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label={`Options for ${game.title}`}
          className="absolute top-2 right-2 flex size-8 items-center justify-center rounded-full bg-ink/80 text-soft opacity-0 transition-opacity pointer-coarse:top-auto pointer-coarse:right-0 pointer-coarse:bottom-0 pointer-coarse:bg-transparent pointer-coarse:opacity-100 group-hover:opacity-100 hover:text-text focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:outline-none data-popup-open:opacity-100"
        >
          <MoreHorizontal className="size-4" strokeWidth={1.8} />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem
            onClick={() => onFavorite(game.id, !favorite).catch(logFailure("changing a favorite from the library"))}
          >
            {favorite ? <HeartOff className="size-4" /> : <Heart className="size-4" />}
            {favorite ? "Remove from favorites" : "Add to favorites"}
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => onEdit(game)}>
            <Pencil className="size-4" />
            Edit
          </DropdownMenuItem>
          <DropdownMenuItem variant="destructive" onClick={() => onDelete(game)}>
            <Trash2 className="size-4" />
            Delete
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </li>
  );
});
