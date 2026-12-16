// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Link } from "react-router";
import type { GameLabel } from "@/components/charts/play-card";
import { MonthHeatmap } from "@/components/charts/YearHeatmap";
import { PageSection } from "@/components/layout/Page";
import { Cover } from "@/components/media/Cover";
import { monthName, type MonthRecap } from "@/lib/month-recap";
import { monthKey, type MonthStats } from "@/lib/stats";
import { formatDayAndMonth } from "@/lib/time";
import { capitalize, countWords } from "@/lib/words";
import { streakSentence } from "@/lib/year-sentences";

/**
 * The sections of a month on Stats that a year has not: the calendar of its
 * days, the games new in the journal and the games finished in it.
 */
export function MonthSections({
  stats,
  recap,
  current,
  now,
  labelOf,
  titleOf,
  covers,
  onOpenDay,
}: {
  stats: MonthStats;
  recap: MonthRecap;
  /** This month, which may still get more play. */
  current: boolean;
  now: Date;
  labelOf: (gameId: string) => GameLabel;
  titleOf: (gameId: string) => string;
  covers: Record<string, string>;
  onOpenDay: (day: Date) => void;
}) {
  const named = monthName(stats.year, stats.month, now);
  const some = (count: number) => (count === 1 ? "A game" : capitalize(countWords(count, "game")));
  return (
    <>
      <PageSection title="Every day" description={streakSentence(stats.longestStreak, stats.currentStreak, current, "month")}>
        <MonthHeatmap
          // A day the keyboard was on belongs to its month.
          key={monthKey(stats.year, stats.month)}
          year={stats.year}
          month={stats.month}
          beganOn={stats.beganOn}
          days={stats.days}
          played={stats.played}
          now={now}
          labelOf={labelOf}
          onOpenDay={onOpenDay}
        />
      </PageSection>
      {recap.newGames.length > 0 && (
        <PageSection
          title="New in your journal"
          description={`${some(recap.newGames.length)} that joined your journal in ${named}.`}
        >
          <CoverList
            games={recap.newGames.map((game) => ({ gameId: game.gameId, note: `Since ${formatDayAndMonth(game.at)}` }))}
            titleOf={titleOf}
            covers={covers}
          />
        </PageSection>
      )}
      {recap.finished.length > 0 && (
        <PageSection
          title={current ? "Finished this month" : `Finished in ${named}`}
          description={`${some(recap.finished.length)} you marked as finished.`}
        >
          <CoverList
            games={recap.finished.map((game) => ({ gameId: game.gameId, note: `On ${formatDayAndMonth(game.at)}` }))}
            titleOf={titleOf}
            covers={covers}
          />
        </PageSection>
      )}
    </>
  );
}

/** Games as covers in a row that wraps, each with its title and a short note under it. */
function CoverList({
  games,
  titleOf,
  covers,
}: {
  games: { gameId: string; note: string }[];
  titleOf: (gameId: string) => string;
  covers: Record<string, string>;
}) {
  return (
    <ul className="flex flex-wrap gap-5">
      {games.map(({ gameId, note }) => (
        <li key={gameId} className="w-[calc(120px*var(--body-growth))]">
          <Link
            to={`/library/${gameId}`}
            className="group block rounded-md focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
          >
            <Cover title={titleOf(gameId)} src={covers[gameId] ?? null} className="aspect-[3/4] w-full p-2.5 text-lg" />
            <span className="mt-2 block truncate text-ui text-soft transition-colors group-hover:text-text">
              {titleOf(gameId)}
            </span>
            <span className="block text-xs text-faint">{note}</span>
          </Link>
        </li>
      ))}
    </ul>
  );
}
