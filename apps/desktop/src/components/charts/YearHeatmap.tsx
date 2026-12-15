// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { memo, useCallback, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { DAYS_PER_WEEK, HEATMAP_MONTHS_BELOW_PX, MONTHS_PER_YEAR } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { heatLevel } from "@/lib/stats";
import { startOfDay, toDayKey, UI_LOCALE, weekdayOf } from "@/lib/time";
import { useTextWidth } from "@/lib/use-width";
import { cn } from "@/lib/utils";
import { cardPosition, describePlay, type GameLabel } from "./play-card";
import { useCardDismissal } from "./card-dismissal";
import { PlayCard } from "./PlayCard";

/** One class per heat level. The share card repeats the accent shares. */
const LEVELS = ["bg-raised", "bg-accent/20", "bg-accent/35", "bg-accent/55", "bg-accent/75", "bg-accent"];
const WEEKDAY_LABELS = ["Mon", "", "Wed", "", "Fri", "", ""];

/** Weeks from the Monday on or before the first day to the week of the last. */
function weeksBetween(first: Date, last: Date): Date[][] {
  const weeks: Date[][] = [];
  let monday = startOfDay(first, -weekdayOf(first));
  while (monday <= last) {
    const start = monday;
    weeks.push(Array.from({ length: DAYS_PER_WEEK }, (_, index) => startOfDay(start, index)));
    monday = startOfDay(start, DAYS_PER_WEEK);
  }
  return weeks;
}

const cellId = (day: Date) => `heatmap-${toDayKey(day)}`;

// Made once, since a year of cells formats hundreds of dates on every render.
const DAY_NAME = new Intl.DateTimeFormat(UI_LOCALE, { weekday: "long", day: "numeric", month: "long" });
const MONTH_SHORT = new Intl.DateTimeFormat(UI_LOCALE, { month: "short" });
const MONTH_LONG = new Intl.DateTimeFormat(UI_LOCALE, { month: "long" });
/** The first letters of the days, Monday first, from a week that starts on a Monday. */
const WEEKDAY_LETTERS = Array.from({ length: DAYS_PER_WEEK }, (_, index) =>
  new Intl.DateTimeFormat(UI_LOCALE, { weekday: "narrow" }).format(new Date(2024, 0, 1 + index)),
);
const dayName = (day: Date) => DAY_NAME.format(day);

/** A day's time played, from `played` or, for one game, from its runtime. */
function playedOn(key: string, days: Map<string, BucketPlay>, played: Map<string, number> | undefined): number {
  return played ? (played.get(key) ?? 0) : (days.get(key)?.runtimeMs ?? 0);
}

/**
 * The year as a calendar, one square per day, brighter the more time was
 * played, the time the journal shows for the day: a row of weeks, or in a
 * narrow box twelve month calendars, whose days stay large enough to see and
 * to tap. Pointing at a day, or moving to it with the arrow keys, shows what
 * was played. A click or Enter opens the day in the journal.
 */
export const YearHeatmap = memo(function YearHeatmap({
  year,
  days,
  played,
  now,
  labelOf,
  onOpenDay,
}: {
  year: number;
  /** Each game's time per day, for the cards. */
  days: Map<string, BucketPlay>;
  /**
   * Time with a game running per day, games side by side counted once.
   * Left out for one game, whose runtime is its time played.
   */
  played?: Map<string, number>;
  now: Date;
  labelOf: (gameId: string) => GameLabel;
  onOpenDay: (day: Date) => void;
}) {
  const weeks = useMemo(() => weeksBetween(new Date(year, 0, 1), new Date(year, 11, 31)), [year]);
  const today = startOfDay(now);
  const first = new Date(year, 0, 1);
  const last = new Date(year, 11, 31) < today ? new Date(year, 11, 31) : today;
  const figure = useRef<HTMLElement>(null);
  const width = useTextWidth(figure);
  const byMonth = width < HEATMAP_MONTHS_BELOW_PX;
  const frame = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<Date | null>(null);
  // Placed for one shape of the year, so a card shows only while the year keeps it.
  const [shown, setShown] = useState<{ day: Date; style: CSSProperties; byKeyboard: boolean; byMonth: boolean } | null>(null);
  useCardDismissal(frame, shown !== null, () => setShown(null));

  const show = useCallback(
    (day: Date, byKeyboard: boolean, anchor?: Element | null) => {
      const cell = anchor ?? document.getElementById(cellId(day));
      if (!cell || !frame.current) return;
      const style = cardPosition(cell.getBoundingClientRect(), frame.current.getBoundingClientRect());
      setShown({ day, byKeyboard, byMonth, style });
    },
    [byMonth],
  );
  const moveTo = (day: Date) => {
    const clamped = day < first ? first : day > last ? last : day;
    setFocused(clamped);
    show(clamped, true);
  };

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const from = focused ?? last;
    // Days run down a week's column in the row of weeks, along a week's row in a month.
    const day = byMonth ? 1 : DAYS_PER_WEEK;
    const week = DAYS_PER_WEEK / day;
    const steps: Record<string, () => Date> = {
      ArrowUp: () => startOfDay(from, -week),
      ArrowDown: () => startOfDay(from, week),
      ArrowLeft: () => startOfDay(from, -day),
      ArrowRight: () => startOfDay(from, day),
      Home: () => first,
      End: () => last,
    };
    if (steps[event.key]) {
      event.preventDefault();
      moveTo(steps[event.key]());
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onOpenDay(from);
    }
  }

  return (
    <figure ref={figure} className="@container flex flex-col gap-3">
      <div ref={frame} className="relative">
        <div
          role="grid"
          aria-label={`Time played on every day of ${year}. Arrow keys move between days, Enter opens the day in the journal.`}
          aria-activedescendant={focused ? cellId(focused) : undefined}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onFocus={(event) => {
            // A click focuses the grid too, and shows its day by itself.
            if (event.currentTarget.matches(":focus-visible")) moveTo(focused ?? last);
          }}
          onBlur={() => setShown((current) => (current?.byKeyboard ? null : current))}
          onMouseLeave={() => setShown((current) => (current?.byKeyboard ? current : null))}
          className={cn(
            "grid rounded-[3px] outline-none focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:ring-offset-4 focus-visible:ring-offset-ink",
            byMonth ? "grid-cols-3 gap-x-4 gap-y-3 @min-[420px]:grid-cols-4" : "gap-[3px]",
          )}
          style={byMonth ? undefined : { gridTemplateColumns: `auto repeat(${weeks.length}, minmax(0, 1fr))` }}
        >
          {byMonth ? (
            <HeatmapMonths
              year={year}
              today={today.getTime()}
              days={days}
              played={played}
              labelOf={labelOf}
              ringed={focused && shown?.byKeyboard ? toDayKey(focused) : null}
              onPoint={show}
              onOpenDay={onOpenDay}
            />
          ) : (
            <HeatmapRows
              weeks={weeks}
              year={year}
              today={today.getTime()}
              days={days}
              played={played}
              labelOf={labelOf}
              ringed={focused && shown?.byKeyboard ? toDayKey(focused) : null}
              onPoint={show}
              onOpenDay={onOpenDay}
            />
          )}
        </div>
        {shown?.byMonth === byMonth && (
          <PlayCard
            label={dayName(shown.day)}
            play={days.get(toDayKey(shown.day))}
            playedMs={playedOn(toDayKey(shown.day), days, played)}
            labelOf={labelOf}
            hint={shown.byKeyboard ? "Enter opens this day in the journal" : "Click to open this day in the journal"}
            style={shown.style}
          />
        )}
      </div>
      <figcaption className="flex items-center justify-end gap-1.5 text-xs text-faint">
        Less
        {LEVELS.map((level) => (
          <span key={level} className={cn("size-2.5 rounded-[2px]", level)} />
        ))}
        More
      </figcaption>
    </figure>
  );
});

/** What the days need to draw themselves, apart from the card so pointing at a day does not draw them again. */
interface DayProps {
  /** Midnight of today, in milliseconds. Later days are blank. */
  today: number;
  days: Map<string, BucketPlay>;
  played: Map<string, number> | undefined;
  labelOf: (gameId: string) => GameLabel;
  /** The day the keyboard is on, by `toDayKey`. */
  ringed: string | null;
  onPoint: (day: Date, byKeyboard: boolean, anchor: Element) => void;
  onOpenDay: (day: Date) => void;
}

/** The month names and the days as a row of weeks. */
const HeatmapRows = memo(function HeatmapRows({ weeks, year, ...props }: DayProps & { weeks: Date[][]; year: number }) {
  return (
    <>
      <div role="row" className="contents">
        <span role="columnheader" />
        {weeks.map((week) => {
          const firstOfMonth = week.find((day) => day.getDate() === 1 && day.getFullYear() === year);
          return (
            <span
              key={week[0].getTime()}
              role="columnheader"
              className="h-4 text-tick whitespace-nowrap text-faint tabular-nums"
            >
              {firstOfMonth && MONTH_SHORT.format(firstOfMonth)}
            </span>
          );
        })}
      </div>
      {WEEKDAY_LABELS.map((label, weekday) => (
        <div key={weekday} role="row" className="contents">
          {/* Out of the flow, so a label never makes its row taller than the days. */}
          <span role="rowheader" className="relative w-8">
            <span className="absolute inset-y-0 left-0 flex items-center text-tick leading-none text-faint">
              {label}
            </span>
          </span>
          {weeks.map((week) => (
            <Day key={week[weekday].getTime()} day={week[weekday]} shown={week[weekday].getFullYear() === year} {...props} />
          ))}
        </div>
      ))}
    </>
  );
});

/** The days as twelve month calendars, a week to a row. */
const HeatmapMonths = memo(function HeatmapMonths({ year, ...props }: DayProps & { year: number }) {
  return (
    <>
      {Array.from({ length: MONTHS_PER_YEAR }, (_, month) => {
        const first = new Date(year, month, 1);
        return (
          <div key={month} role="rowgroup" aria-label={MONTH_LONG.format(first)} className="@container flex min-w-0 flex-col gap-1.5">
            <span aria-hidden="true" className="text-meta text-faint">
              {MONTH_SHORT.format(first)}
            </span>
            <div className="grid grid-cols-7 gap-[2px]">
              <div
                aria-hidden="true"
                className="contents"
                data-layout-allow="tiny-text -- the letters keep to the width of their day, which does not grow with the text size"
              >
                {/* A seventh of the month less the gaps, so a wide letter stays inside its day, and never below the probe's floor. */}
                {WEEKDAY_LETTERS.map((letter, index) => (
                  <span key={index} className="text-center text-[max(9px,min(var(--text-tick),13cqw))] leading-none text-faint">
                    {letter}
                  </span>
                ))}
              </div>
              {weeksBetween(first, new Date(year, month + 1, 0)).map((week) => (
                <div key={week[0].getTime()} role="row" className="contents">
                  {week.map((day) => (
                    <Day key={day.getTime()} day={day} shown={day.getMonth() === month} {...props} />
                  ))}
                </div>
              ))}
            </div>
          </div>
        );
      })}
    </>
  );
});

/**
 * One day, blank before it came, and left out where it belongs to the next
 * or last stretch. A blank day is an empty cell of its row, so a screen
 * reader names every day under its own week.
 */
function Day({ day, shown, today, days, played, labelOf, ringed, onPoint, onOpenDay }: DayProps & { day: Date; shown: boolean }) {
  if (!shown || day.getTime() > today) {
    return <span role="gridcell" className={cn("aspect-square rounded-[2px]", shown ? "bg-raised/40" : "invisible")} />;
  }
  const key = toDayKey(day);
  const play = days.get(key);
  const playedMs = playedOn(key, days, played);
  return (
    // eslint-disable-next-line jsx-a11y-x/click-events-have-key-events, jsx-a11y-x/interactive-supports-focus -- the grid takes the focus and the keys and points at its cell
    <span
      id={cellId(day)}
      role="gridcell"
      aria-label={describePlay(dayName(day), play, labelOf, playedMs)}
      onMouseEnter={(event) => onPoint(day, false, event.currentTarget)}
      onClick={() => onOpenDay(day)}
      className={cn(
        "aspect-square cursor-pointer rounded-[2px] transition-shadow",
        LEVELS[heatLevel(playedMs)],
        key === ringed && "ring-2 ring-text ring-offset-1 ring-offset-ink",
      )}
    />
  );
}
