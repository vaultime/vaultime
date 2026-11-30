// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Link } from "react-router";
import { Cover } from "@/components/media/Cover";
import { LastPlayed } from "@/features/library/components/LastPlayed";
import type { GameSummary } from "@/features/library/library-context";
import { formatHoursShort } from "@/lib/time";
import { cn } from "@/lib/utils";

// Only as many covers as fit in one row. The columns grow with the page.
const VISIBLE = ["", "", "", "hidden @lg:flex", "hidden @4xl:flex", "hidden @5xl:flex", "hidden @6xl:flex"];

/** The games played recently, one row of covers. */
export function Shelf({
  games,
  playing,
  totalCount,
  onShowAll,
}: {
  games: GameSummary[];
  playing: ReadonlySet<string>;
  totalCount: number;
  onShowAll: () => void;
}) {
  return (
    <section aria-labelledby="shelf-title" className="@container px-(--gutter) pt-8">
      <div className="flex items-baseline justify-between">
        <h2 id="shelf-title" className="font-display text-lg">
          Continue playing
        </h2>
        <button
          type="button"
          onClick={onShowAll}
          className="text-sm text-accent transition-colors hover:text-text focus-visible:underline focus-visible:outline-none"
        >
          All {totalCount} games
        </button>
      </div>
      <ul className="mt-5 grid grid-cols-3 gap-4 @lg:grid-cols-4 @lg:gap-5 @4xl:grid-cols-5 @5xl:grid-cols-6 @6xl:grid-cols-7">
        {games.slice(0, VISIBLE.length).map((summary, index) => (
          <li key={summary.game.id} className={cn("flex", VISIBLE[index])}>
            <Link
              to={`/library/${summary.game.id}`}
              className="group flex w-full min-w-0 flex-col gap-2.5 rounded-md focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:ring-offset-4 focus-visible:ring-offset-ink focus-visible:outline-none"
            >
              {/* The cover shows the title only as a picture. */}
              <span className="sr-only">{summary.game.title}</span>
              <Cover
                title={summary.game.title}
                src={summary.cover}
                variant="card"
                className="aspect-[3/4] w-full p-3.5 text-2xl transition-transform duration-300 group-hover:-translate-y-1"
              />
              {/* When and how long on two lines where the cover is narrow. */}
              <span className="flex flex-col gap-x-2 text-ui text-faint @lg:flex-row @lg:items-baseline @lg:justify-between">
                <span className={cn("truncate", playing.has(summary.game.id) && "text-accent")}>
                  {playing.has(summary.game.id)
                    ? "Playing now"
                    : summary.lastPlayedAt && <LastPlayed at={summary.lastPlayedAt} />}
                </span>
                <span className="shrink-0 tabular-nums">{formatHoursShort(summary.totalMs)}</span>
              </span>
            </Link>
          </li>
        ))}
      </ul>
    </section>
  );
}
