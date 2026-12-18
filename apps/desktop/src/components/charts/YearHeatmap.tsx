// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { memo, useCallback, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { DAYS_PER_WEEK, HEATMAP_MONTHS_BELOW_PX, MONTHS_PER_YEAR } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { heatLevel } from "@/lib/stats";
import { formatMonthAndYear, startOfDay, toDayKey, UI_LOCALE, weekdayOf } from "@/lib/time";
import { useTextWidth } from "@/lib/use-width";
import { cn } from "@/lib/utils";
import { cardPosition, describePlay, type GameLabel } from "./play-card";
import { useCardDismissal } from "./card-dismissal";
import { usePointedAt } from "./pointed-at";
import { BLANK_DAY, DAY_NUMBER_BACKING, HEAT_FILLS } from "./heat-levels";
import { PlayCard } from "./PlayCard";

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
const DAY_NAME_AND_YEAR = new Intl.DateTimeFormat(UI_LOCALE, { weekday: "long", day: "numeric", month: "long", year: "numeric" });
const MONTH_SHORT = new Intl.DateTimeFormat(UI_LOCALE, { month: "short" });
const MONTH_LONG = new Intl.DateTimeFormat(UI_LOCALE, { month: "long" });
/** The names of the days, Monday first, from a week that starts on a Monday. */
const weekdayNames = (weekday: "narrow" | "short") =>
  Array.from({ length: DAYS_PER_WEEK }, (_, index) =>
    new Intl.DateTimeFormat(UI_LOCALE, { weekday }).format(new Date(2024, 0, 1 + index)),
  );
const WEEKDAY_LETTERS = weekdayNames("narrow");
const WEEKDAY_SHORT = weekdayNames("short");
const dayName = (day: Date) => DAY_NAME.format(day);

/** A day's time played, from `played` or, for one game, from its runtime. */
function playedOn(key: string, days: Map<string, BucketPlay>, played: Map<string, number> | undefined): number {
  return played ? (played.get(key) ?? 0) : (days.get(key)?.runtimeMs ?? 0);
}

interface HeatmapProps {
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
}

/**
 * The year as a calendar, one square per day, brighter the more time was
 * played, the time the journal shows for the day: a row of weeks, or in a
 * narrow box twelve month calendars, whose days stay large enough to see and
 * to tap. Pointing at a day, or moving to it with the arrow keys, shows what
 * was played. A click or Enter opens the day in the journal.
 */
export const YearHeatmap = memo(function YearHeatmap(props: HeatmapProps) {
  return <Heatmap {...props} month={null} />;
});

/**
 * One month of the year's calendar, larger, a week to a row with each day
 * numbered, and the same cards, keys and clicks. Days before the history
 * began are blank, as are those still to come.
 */
export const MonthHeatmap = memo(function MonthHeatmap(
  props: HeatmapProps & {
    /** January is 0. */
    month: number;
    /** The day the history began, when in this month. */
    beganOn: Date | null;
  },
) {
  return <Heatmap {...props} />;
});

function Heatmap({
  year,
  month,
  beganOn = null,
  days,
  played,
  now,
  labelOf,
  onOpenDay,
}: HeatmapProps & { month: number | null; beganOn?: Date | null }) {
  // Only the row of weeks of a year takes them, so a month works out none.
  const weeks = useMemo(
    () => (month === null ? weeksBetween(new Date(year, 0, 1), new Date(year, 11, 31)) : []),
    [year, month],
  );
  const today = startOfDay(now);
  const first = new Date(year, month ?? 0, 1);
  // The keys stay off the blank days before the history began.
  const began = beganOn && beganOn > first ? startOfDay(beganOn) : first;
  const end = month === null ? new Date(year, 11, 31) : new Date(year, month + 1, 0);
  const last = end < today ? end : today;
  const figure = useRef<HTMLElement>(null);
  const width = useTextWidth(figure);
  // A month always reads as a calendar of its own.
  const byMonth = month !== null || width < HEATMAP_MONTHS_BELOW_PX;
  const frame = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<Date | null>(null);
  // Placed for one shape of the year, so a card shows only while the year keeps it.
  const [shown, setShown] = useState<{ day: Date; style: CSSProperties; byKeyboard: boolean; byMonth: boolean } | null>(null);
  useCardDismissal(frame, shown !== null, () => setShown(null));
  const pointed = usePointedAt();

  const show = useCallback(
    (day: Date, byKeyboard: boolean, anchor?: Element | null) => {
      const cell = anchor ?? document.getElementById(cellId(day));
      if (!cell || !frame.current) return;
      const style = cardPosition(cell.getBoundingClientRect(), frame.current.getBoundingClientRect());
      setShown({ day, byKeyboard, byMonth, style });
    },
    [byMonth],
  );
  const onPoint = useCallback(
    (day: Date, anchor: Element) => {
      if (pointed.onto(cellId(day))) show(day, false, anchor);
    },
    [pointed, show],
  );
  const moveTo = (day: Date) => {
    const clamped = day < began ? began : day > last ? last : day;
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
      Home: () => began,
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
          aria-label={`Time played on every day of ${month === null ? year : formatMonthAndYear(first)}. Arrow keys move between days, Enter opens the day in the journal.`}
          aria-activedescendant={focused ? cellId(focused) : undefined}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onFocus={(event) => {
            // A click focuses the grid too, and shows its day by itself.
            if (event.currentTarget.matches(":focus-visible")) moveTo(focused ?? last);
          }}
          onBlur={() => setShown((current) => (current?.byKeyboard ? null : current))}
          onMouseLeave={() => {
            pointed.off();
            setShown((current) => (current?.byKeyboard ? current : null));
          }}
          className={cn(
            "grid rounded-[3px] outline-none focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:ring-offset-4 focus-visible:ring-offset-ink",
            month !== null
              ? "max-w-[420px] grid-cols-[repeat(7,minmax(36px,1fr))] gap-1.5"
              : byMonth
                ? "grid-cols-3 gap-x-4 gap-y-3 @min-[420px]:grid-cols-4"
                : "gap-[3px]",
          )}
          style={byMonth ? undefined : { gridTemplateColumns: `auto repeat(${weeks.length}, minmax(0, 1fr))` }}
        >
          {month !== null ? (
            <HeatmapMonth
              year={year}
              month={month}
              began={began.getTime()}
              today={today.getTime()}
              days={days}
              played={played}
              labelOf={labelOf}
              ringed={focused && shown?.byKeyboard ? toDayKey(focused) : null}
              onPoint={onPoint}
              onOpenDay={onOpenDay}
            />
          ) : byMonth ? (
            <HeatmapMonths
              year={year}
              began={began.getTime()}
              today={today.getTime()}
              days={days}
              played={played}
              labelOf={labelOf}
              ringed={focused && shown?.byKeyboard ? toDayKey(focused) : null}
              onPoint={onPoint}
              onOpenDay={onOpenDay}
            />
          ) : (
            <HeatmapRows
              weeks={weeks}
              year={year}
              began={began.getTime()}
              today={today.getTime()}
              days={days}
              played={played}
              labelOf={labelOf}
              ringed={focused && shown?.byKeyboard ? toDayKey(focused) : null}
              onPoint={onPoint}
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
      <figcaption className={cn("flex items-center justify-end gap-1.5 text-xs text-faint", month !== null && "max-w-[420px]")}>
        Less
        {HEAT_FILLS.map((level) => (
          <span key={level} className={cn("size-2.5 rounded-[2px]", level)} />
        ))}
        More
      </figcaption>
    </figure>
  );
}

/** What the days need to draw themselves, apart from the card so pointing at a day does not draw them again. */
interface DayProps {
  /** Midnight of the first day of the history shown, in milliseconds. Earlier days are blank. */
  began: number;
  /** Midnight of today, in milliseconds. Later days are blank. */
  today: number;
  days: Map<string, BucketPlay>;
  played: Map<string, number> | undefined;
  labelOf: (gameId: string) => GameLabel;
  /** The day the keyboard is on, by `toDayKey`. */
  ringed: string | null;
  onPoint: (day: Date, anchor: Element) => void;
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
            <Day
              key={week[weekday].getTime()}
              day={week[weekday]}
              shown={week[weekday].getFullYear() === year}
              period={String(year)}
              {...props}
            />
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
                    <Day key={day.getTime()} day={day} shown={day.getMonth() === month} period={MONTH_LONG.format(first)} {...props} />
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

/** One month, a week to a row under the names of the days, each day with its number. */
const HeatmapMonth = memo(function HeatmapMonth({ year, month, ...props }: DayProps & { year: number; month: number }) {
  const first = new Date(year, month, 1);
  return (
    <>
      <div role="row" className="contents">
        {WEEKDAY_SHORT.map((name) => (
          <span key={name} role="columnheader" className="pb-0.5 text-center text-tick text-faint">
            {name}
          </span>
        ))}
      </div>
      {weeksBetween(first, new Date(year, month + 1, 0)).map((week) => (
        <div key={week[0].getTime()} role="row" className="contents">
          {week.map((day) => (
            <Day
              key={day.getTime()}
              day={day}
              shown={day.getMonth() === month}
              period={MONTH_LONG.format(first)}
              numbered
              {...props}
            />
          ))}
        </div>
      ))}
    </>
  );
});

/**
 * One day, blank before the history began and before it came, and empty
 * where it belongs to the next or last stretch. Each stays a cell of its
 * row in the accessibility tree, which leaves out a cell drawn hidden, so a
 * screen reader names every day under its own week and weekday, and says
 * why a day it cannot open is blank or empty.
 */
function Day({
  day,
  shown,
  period,
  numbered = false,
  began,
  today,
  days,
  played,
  labelOf,
  ringed,
  onPoint,
  onOpenDay,
}: DayProps & {
  day: Date;
  /** Whether it belongs to the stretch drawn, the year or the month. */
  shown: boolean;
  /** The stretch drawn, "2026" or "November", which a day of another one lies outside. */
  period: string;
  numbered?: boolean;
}) {
  // A month's days show their numbers, also those still to come.
  const number = (backed: boolean) =>
    numbered &&
    shown && (
      <span aria-hidden="true" className={cn("text-fine leading-none tabular-nums", backed && DAY_NUMBER_BACKING)}>
        {day.getDate()}
      </span>
    );
  const box = numbered ? "flex items-start justify-start rounded-[4px] p-1" : "rounded-[2px]";
  if (!shown || day.getTime() > today || day.getTime() < began) {
    const label = !shown
      ? `${DAY_NAME_AND_YEAR.format(day)}, outside ${period}`
      : `${dayName(day)}, ${day.getTime() > today ? "still to come" : "before Vaultime began counting"}`;
    // A day of another stretch has no fill or number, so it shows as empty room.
    return (
      <span role="gridcell" aria-disabled="true" aria-label={label} className={cn("aspect-square", box, shown && BLANK_DAY)}>
        {number(false)}
      </span>
    );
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
      onMouseMove={(event) => onPoint(day, event.currentTarget)}
      onClick={() => onOpenDay(day)}
      className={cn(
        "aspect-square cursor-pointer transition-shadow",
        box,
        HEAT_FILLS[heatLevel(playedMs)],
        key === ringed && "ring-2 ring-text ring-offset-1 ring-offset-ink",
      )}
    >
      {number(true)}
    </span>
  );
}
