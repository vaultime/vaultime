// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import { ActiveIdleLegend, PlayBars, type PlayPoint } from "@/components/charts/PlayBars";
import { YearHeatmap } from "@/components/charts/YearHeatmap";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useAppearance } from "@/features/appearance/appearance-context";
import { usePlaying } from "@/features/library/library-context";
import { GAME_HISTORY_DAYS, GAME_HISTORY_MONTHS, LIVE_TOTALS_REFRESH_MS } from "@/lib/constants";
import { markColors, type GameTint } from "@/lib/game-tint";
import { groupByBucket } from "@/lib/play-totals";
import * as api from "@/lib/tauri";
import { formatMonthAndYear, parseVaultimeDate, startOfDay, toDayKey, UI_LOCALE, weekdayOf } from "@/lib/time";
import type { PlayBucket, PlayTotal, Session } from "@/lib/types";
import { useRefreshWhile } from "@/lib/use-refresh-while";
import { describeError } from "@/lib/utils";
import { numberWords } from "@/lib/words";

type Range = "days" | "months" | "years" | "calendar";

const RANGES: Record<Range, string> = {
  days: `${GAME_HISTORY_DAYS} days`,
  months: `${GAME_HISTORY_MONTHS} months`,
  years: "Years",
  calendar: "Every day",
};

// Made once, since a range formats a date or two per column on every render.
const DAY_LABEL = new Intl.DateTimeFormat(UI_LOCALE, { day: "numeric", month: "short" });
const DAY_NAME = new Intl.DateTimeFormat(UI_LOCALE, { weekday: "long", day: "numeric", month: "long" });
const MONTH_LABEL = new Intl.DateTimeFormat(UI_LOCALE, { month: "short" });

function monthKey(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}`;
}

/** What a range asks the core for: from, to and the bucket. */
function queryOf(range: Range, now: Date, firstYear: number): [string, string, PlayBucket] {
  const today = startOfDay(now);
  const tomorrow = toDayKey(startOfDay(today, 1));
  switch (range) {
    case "days":
      return [toDayKey(startOfDay(today, -(GAME_HISTORY_DAYS - 1))), tomorrow, "day"];
    case "months":
      return [
        toDayKey(new Date(today.getFullYear(), today.getMonth() - (GAME_HISTORY_MONTHS - 1), 1)),
        toDayKey(new Date(today.getFullYear(), today.getMonth() + 1, 1)),
        "month",
      ];
    case "years":
      return [`${firstYear}-01-01`, `${today.getFullYear() + 1}-01-01`, "year"];
    case "calendar":
      return [`${today.getFullYear()}-01-01`, `${today.getFullYear() + 1}-01-01`, "day"];
  }
}

/** The columns of a range, oldest first, with nothing played filled in as zero, the days named on each Monday. */
function pointsOf(range: Exclude<Range, "calendar">, totals: PlayTotal[], now: Date, firstYear: number): PlayPoint[] {
  const byKey = new Map(totals.map((total) => [total.bucket, total]));
  const point = (key: string, label: string, name: string): PlayPoint => ({
    key,
    label,
    name,
    activeMs: byKey.get(key)?.active_ms ?? 0,
    idleMs: byKey.get(key)?.idle_ms ?? 0,
  });
  if (range === "days") {
    return Array.from({ length: GAME_HISTORY_DAYS }, (_, index) => {
      const day = startOfDay(now, -(GAME_HISTORY_DAYS - 1 - index));
      return { ...point(toDayKey(day), DAY_LABEL.format(day), DAY_NAME.format(day)), mark: weekdayOf(day) === 0 };
    });
  }
  if (range === "months") {
    return Array.from({ length: GAME_HISTORY_MONTHS }, (_, index) => {
      const month = new Date(now.getFullYear(), now.getMonth() - (GAME_HISTORY_MONTHS - 1 - index), 1);
      return point(monthKey(month), MONTH_LABEL.format(month), formatMonthAndYear(month));
    });
  }
  return Array.from({ length: now.getFullYear() - firstYear + 1 }, (_, index) => {
    const year = String(firstYear + index);
    return point(year, year, year);
  });
}

/**
 * A game's play over the last days, months or years, or every day of this
 * year, from the core's quarter hour slices.
 */
export function GameHistory({
  gameId,
  sessions,
  tint,
  title,
}: {
  gameId: string;
  /** The game's sessions, so the history reloads when one starts or ends. */
  sessions: Session[];
  tint: GameTint;
  title: string;
}) {
  const navigate = useNavigate();
  const { accentHues, mode } = useAppearance();
  const color = markColors([tint.colors], accentHues, mode)[0].color;
  const playing = usePlaying().has(gameId);
  // Reads again while a game runs and the window is seen, and when it shows again.
  const refreshed = useRefreshWhile(playing, LIVE_TOTALS_REFRESH_MS);
  const [range, setRange] = useState<Range>("days");
  // The last range read, with the first year it was read for. It stays until
  // the next one comes, so the page under it does not move up and back.
  const [loaded, setLoaded] = useState<{ range: Range; firstYear: number; totals: PlayTotal[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Counts Try again, which reads once more.
  const [attempt, setAttempt] = useState(0);
  const now = new Date();
  // The year the game's play first lies in, as the core finds it, which a
  // clock set back while it ran may place before its first session's start.
  const [first, setFirst] = useState<{ gameId: string; year: number | null } | null>(null);
  const [firstError, setFirstError] = useState<string | null>(null);
  const firstYear = Math.min(first?.gameId === gameId ? (first.year ?? now.getFullYear()) : now.getFullYear(), now.getFullYear());

  useEffect(() => {
    let cancelled = false;
    api.getFirstPlay(gameId).then(
      (found) => {
        if (cancelled) return;
        setFirst({ gameId, year: found ? parseVaultimeDate(found).getFullYear() : null });
        setFirstError(null);
      },
      (readError) => {
        if (!cancelled) setFirstError(describeError(readError));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [gameId, sessions, attempt]);

  useEffect(() => {
    let cancelled = false;
    const [from, to, bucket] = queryOf(range, new Date(), firstYear);
    api
      .getPlayTotals(from, to, bucket, gameId)
      .then((totals) => {
        if (cancelled) return;
        setLoaded({ range, firstYear, totals });
        setError(null);
      })
      .catch((loadError) => {
        if (!cancelled) setError(describeError(loadError));
      });
    return () => {
      cancelled = true;
    };
  }, [range, gameId, firstYear, sessions, refreshed, attempt]);

  // A range that could not be read never shows another one's bars under its notice.
  const shown = loaded && (loaded.range === range || !error) ? loaded : null;
  return (
    <section aria-labelledby="history-title" className="flex flex-col gap-3.5">
      <div className="flex flex-wrap items-baseline justify-between gap-3">
        <h2 id="history-title" className="font-display text-lg">
          History
        </h2>
        <div className="ml-auto flex max-w-full min-w-0 flex-wrap items-center justify-end gap-x-4 gap-y-2">
          {(shown?.range ?? range) !== "calendar" && <ActiveIdleLegend />}
          <div className="strip" data-layout-allow="sideways-scroll -- the ranges scroll as a strip where they do not fit">
            <div role="group" aria-label="Show history by" className="segmented">
              {(Object.keys(RANGES) as Range[]).map((key) => (
                <button
                  key={key}
                  type="button"
                  aria-pressed={range === key}
                  onClick={() => setRange(key)}
                  className="segment"
                >
                  {RANGES[key]}
                </button>
              ))}
            </div>
          </div>
        </div>
      </div>
      {(error ?? firstError) && (
        <Notice tone="warning">
          <span>The history could not be read: {error ?? firstError}</span>
          <Button variant="outline" size="sm" onClick={() => setAttempt((count) => count + 1)}>
            Try again
          </Button>
        </Notice>
      )}
      {shown &&
        (shown.range === "calendar" ? (
          <YearHeatmap
            year={now.getFullYear()}
            days={groupByBucket(shown.totals)}
            now={now}
            labelOf={() => ({ title, color })}
            onOpenDay={(day) => navigate(`/journal?day=${toDayKey(day)}`)}
          />
        ) : (
          <PlayBars
            // Each range starts with no column marked.
            key={shown.range}
            points={pointsOf(shown.range, shown.totals, now, shown.firstYear)}
            label={
              shown.range === "days"
                ? `Active and idle time on each of the last ${numberWords(GAME_HISTORY_DAYS)} days`
                : shown.range === "months"
                  ? `Active and idle time in each of the last ${numberWords(GAME_HISTORY_MONTHS)} months`
                  : "Active and idle time in each year"
            }
            axis={shown.range === "days" ? "marks" : "all"}
            lastLabel={shown.range === "days" ? "Today" : undefined}
            empty={shown.range === "days" ? "Not played on any of these days." : "Not played in this time."}
            onOpenDay={shown.range === "days" ? (day) => navigate(`/journal?day=${day.key}`) : undefined}
          />
        ))}
    </section>
  );
}
