// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Link } from "react-router";
import { Cover } from "@/components/media/Cover";
import type { GameLook } from "@/features/library/library-context";
import { JOURNAL_WEEK_BAR_MIN_SHARE, JOURNAL_WEEK_GAMES } from "@/lib/constants";
import { formatDate, formatHoursMinutes, parseVaultimeDate } from "@/lib/time";
import type { GameTime } from "@/lib/types";
import { numberWords } from "@/lib/words";

/** The games of a week with their covers and their parts of its time played, the game played most first, then its longest day. */
export function WeekGames({
  games,
  byGame,
  fillOf,
  longestDay,
  onDay,
}: {
  games: GameTime[];
  byGame: ReadonlyMap<string, GameLook>;
  /** The game's mark, as its title and strip show it. */
  fillOf: (gameId: string) => string;
  longestDay: { day: string; playedMs: number } | null;
  onDay: (dayKey: string) => void;
}) {
  const shown = games.slice(0, JOURNAL_WEEK_GAMES);
  if (shown.length === 0) return null;
  // The games rank by active time, so the longest bar may be another game's.
  const most = Math.max(...shown.map((time) => time.runtime_ms));
  const more = games.length - shown.length;
  return (
    // In a narrow box the covers take the width and the longest day goes under them.
    <div className="@container border-b border-rule pt-7 pb-6">
      <div className="flex flex-col gap-4 @min-[30em]:flex-row @min-[30em]:items-start @min-[30em]:gap-8">
        <ul
          aria-label="Games this week"
          className="flex min-w-0 flex-1 gap-4 overflow-x-auto pb-1"
          data-layout-allow="sideways-scroll -- a busy week's games scroll in one row"
        >
          {shown.map((time) => {
            const summary = byGame.get(time.game_id);
            const title = summary?.game.title ?? "";
            const share = most > 0 ? Math.max(JOURNAL_WEEK_BAR_MIN_SHARE, time.runtime_ms / most) : 1;
            return (
              <li key={time.game_id} className="w-[88px] shrink-0">
                <Link
                  to={`/library/${time.game_id}`}
                  className="group block rounded-md focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
                >
                  <Cover title={title} src={summary?.cover} className="aspect-[2/3] w-full p-2 text-fine" />
                  <span
                    aria-hidden="true"
                    className="mt-2 block h-[3px] rounded-full"
                    style={{ width: `${share * 100}%`, background: fillOf(time.game_id) }}
                  />
                  <span className="mt-1.5 block truncate text-ui text-soft transition-colors group-hover:text-text">
                    {title}
                  </span>
                  <span className="block text-xs text-faint tabular-nums">{formatHoursMinutes(time.runtime_ms)}</span>
                </Link>
              </li>
            );
          })}
          {more > 0 && <li className="self-center pl-1 text-ui text-faint">and {numberWords(more)} more</li>}
        </ul>
        {longestDay && (
          <button
            type="button"
            onClick={() => onDay(longestDay.day)}
            className="group flex shrink-0 cursor-pointer flex-wrap items-baseline gap-x-3 gap-y-1 rounded-md border-t border-rule pt-4 text-left focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none @min-[30em]:block @min-[30em]:border-t-0 @min-[30em]:border-l @min-[30em]:pt-0 @min-[30em]:pl-8"
          >
            <span className="label-small block basis-full">Longest day</span>
            <span className="font-display block text-lg transition-colors group-hover:text-accent @min-[30em]:mt-1.5">
              {formatDate(parseVaultimeDate(longestDay.day), { weekday: "long" })}
            </span>
            <span className="ml-auto block text-ui text-faint tabular-nums @min-[30em]:ml-0">
              {formatHoursMinutes(longestDay.playedMs)}
            </span>
          </button>
        )}
      </div>
    </div>
  );
}
