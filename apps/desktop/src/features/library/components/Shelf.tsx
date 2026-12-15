// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useId } from "react";
import { Link } from "react-router";
import { Cover } from "@/components/media/Cover";
import { GameStatusIcon } from "@/components/status/GameStatusIcon";
import { LastPlayed } from "@/features/library/components/LastPlayed";
import type { GameSummary } from "@/features/library/library-context";
import { GAME_STATUS_LABELS } from "@/lib/game-status";
import { inProgress, leftOffWords, quietSince, quietWords, type LeftOff } from "@/lib/pick-up";
import { formatHoursShort } from "@/lib/time";
import type { PlayBefore } from "@/lib/types";
import { cn } from "@/lib/utils";

// Only as many covers as fit in one row. The columns grow with the page.
const VISIBLE = ["", "", "", "hidden @lg:flex", "hidden @4xl:flex", "hidden @5xl:flex", "hidden @6xl:flex"];

/**
 * The games to pick up where you left off, in their order, one row of
 * covers. Under each its status where it is in progress, when it was played
 * and how it was left: the note on its newest line, else that line.
 */
export function Shelf({
  games,
  playing,
  leftOff,
  before,
  today,
  totalCount,
  onShowAll,
}: {
  games: GameSummary[];
  playing: ReadonlySet<string>;
  /** How each game was left, by its id. */
  leftOff: Map<string, LeftOff>;
  /** By line, what the play of its game held before it, which its words weigh it against. */
  before: Record<string, PlayBefore>;
  /** The library's day, which the quiet line counts its days to. */
  today: Date;
  totalCount: number;
  onShowAll: () => void;
}) {
  const ids = useId();
  return (
    <section aria-labelledby="shelf-title" className="@container px-(--gutter) pt-8">
      <div className="flex items-baseline justify-between gap-4">
        <h2 id="shelf-title" className="font-display text-lg">
          Pick up where you left off
        </h2>
        <button
          type="button"
          onClick={onShowAll}
          className="shrink-0 text-sm text-accent transition-colors hover:text-text focus-visible:underline focus-visible:outline-none"
        >
          All {totalCount} games
        </button>
      </div>
      <ul className="mt-5 grid grid-cols-3 gap-4 @lg:grid-cols-4 @lg:gap-5 @4xl:grid-cols-5 @5xl:grid-cols-6 @6xl:grid-cols-7">
        {games.slice(0, VISIBLE.length).map((summary, index) => {
          const now = playing.has(summary.game.id);
          const status = inProgress(summary) ? summary.status : null;
          const left = now ? undefined : leftOff.get(summary.game.id);
          // A game in progress left alone says so quietly, in place of when and its hours.
          const quiet = now ? null : quietSince(summary, today);
          const title = `${ids}-title-${index}`;
          const caption = `${ids}-caption-${index}`;
          return (
            <li key={summary.game.id} className={cn("flex", VISIBLE[index])}>
              {/* Named by the title, described by the caption. */}
              <Link
                to={`/library/${summary.game.id}`}
                aria-labelledby={title}
                aria-describedby={caption}
                className="group flex w-full min-w-0 flex-col gap-2.5 rounded-md focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:ring-offset-4 focus-visible:ring-offset-ink focus-visible:outline-none"
              >
                {/* The cover shows the title only as a picture. */}
                <span id={title} className="sr-only">
                  {summary.game.title}
                </span>
                <Cover
                  title={summary.game.title}
                  src={summary.cover}
                  variant="card"
                  className="aspect-[3/4] w-full p-3.5 text-2xl transition-transform duration-300 group-hover:-translate-y-1"
                />
                {/* Measured itself, as the covers narrow with the row. */}
                <span id={caption} className="@container/caption flex min-w-0 flex-col gap-1 text-ui">
                  <span className="flex min-w-0 items-center gap-1.5 text-ui text-faint">
                    {status && (
                      <span title={GAME_STATUS_LABELS[status]} className="flex shrink-0 items-center">
                        <GameStatusIcon status={status} className="size-3.5 text-soft" />
                        <span className="sr-only">{GAME_STATUS_LABELS[status]}, </span>
                      </span>
                    )}
                    <span className={cn("min-w-0 break-words", now && "text-accent")}>
                      {now ? (
                        "Playing now"
                      ) : quiet ? (
                        quietWords(quiet, today)
                      ) : summary.lastPlayedAt ? (
                        <LastPlayed at={summary.lastPlayedAt} />
                      ) : (summary.earlier?.earlier_ms ?? 0) > 0 ? (
                        "Played before Vaultime"
                      ) : (
                        "Not played yet"
                      )}
                    </span>
                    {/* A narrow cover keeps its room for when it was played and how it was left. */}
                    {summary.totalMs > 0 && !quiet && (
                      <span className="ml-auto shrink-0 tabular-nums @max-[11em]/caption:hidden">
                        <span className="sr-only">, </span>
                        {formatHoursShort(summary.totalMs)}
                      </span>
                    )}
                  </span>
                  {left && (
                    // One line under a narrow cover, two where a sentence has room to read: 20 characters of its
                    // type, also at the default size, 155px, where the text is set smaller and more would fit.
                    <span className="@container/left font-prose text-ui">
                      <span className="block truncate leading-snug text-soft @min-[20ch]/left:@min-[155px]/left:line-clamp-2 @min-[20ch]/left:@min-[155px]/left:whitespace-normal">
                        <span className="sr-only">, </span>
                        {leftOffWords(left, before[left.line.id])}
                      </span>
                    </span>
                  )}
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
