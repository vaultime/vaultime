// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { StatTiles, type StatTile } from "@/components/layout/StatTiles";
import { useRunningSession, type GameSummary } from "@/features/library/library-context";
import { RECENT_DAYS } from "@/lib/constants";
import { percentOf } from "@/lib/shares";
import { formatDayPart, formatHoursMinutes } from "@/lib/time";
import type { RecentPlay } from "@/lib/types";
import { capitalize, numberWords, runningName } from "@/lib/words";

/** Four numbers for the last `RECENT_DAYS` days, separated by hairlines. */
export function RecentStats({ recent, summaries }: { recent: RecentPlay; summaries: GameSummary[] }) {
  const gamesCount = recent.games.length;
  // A running session as of the last poll, else as the recent days read it.
  const running = useRunningSession(recent.longest_session?.id ?? "");
  const longest = running ?? recent.longest_session;
  // A game the player hid shows by no title, as Home leaves it out.
  const longestName = runningName(summaries.find((summary) => summary.game.id === longest?.game_id)?.game);
  const longestTitle = longestName && capitalize(longestName);
  const activeShare = percentOf(recent.active_ms, recent.runtime_ms);

  const stats: StatTile[] = [
    {
      label: `Past ${RECENT_DAYS} days`,
      value: formatHoursMinutes(recent.played_ms),
      note: gamesCount > 0 ? `across ${numberWords(gamesCount)} game${gamesCount === 1 ? "" : "s"}` : "Nothing played yet",
    },
    {
      label: "Active share",
      value: `${activeShare} %`,
      note: "of runtime, idle left out",
      accent: recent.runtime_ms > 0,
    },
    {
      label: "Sessions",
      value: String(recent.sessions_count),
      note:
        recent.days_count > 0
          ? `on ${numberWords(recent.days_count)} day${recent.days_count === 1 ? "" : "s"}`
          : "Start a game to add one",
    },
    {
      label: "Longest",
      value: formatHoursMinutes(longest?.counted_runtime_ms ?? 0),
      // The game first, so a note a narrow tile shortens keeps its name.
      note: longest
        ? [longestTitle, formatDayPart(longest.started_at_wall)].filter(Boolean).join(", ")
        : "Nothing yet",
    },
  ];

  return <StatTiles label={`Past ${RECENT_DAYS} days`} tiles={stats} />;
}
