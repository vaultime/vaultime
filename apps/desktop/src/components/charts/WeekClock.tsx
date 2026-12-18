// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { JOURNAL_TICK_HOURS, WEEK_CLOCK_MIN_DOT_PERCENT } from "@/lib/constants";
import { formatClockTime, formatHoursMinutes } from "@/lib/time";
import { cn } from "@/lib/utils";
import { useCardDismissal } from "./card-dismissal";
import { usePointedAt } from "./pointed-at";
import { cardPosition } from "./play-card";
import { ChartCard } from "./PlayCard";

const WEEKDAYS = ["Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays", "Sundays"];
const WEEKDAY_LABELS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

const hourLabel = (hour: number) => formatClockTime(new Date(2000, 0, 1, hour));

/** One hour of one weekday. */
interface Cell {
  weekday: number;
  hour: number;
}

const cellId = ({ weekday, hour }: Cell) => `week-clock-${weekday}-${hour}`;
const hourName = ({ weekday, hour }: Cell) => `${WEEKDAYS[weekday]} ${hourLabel(hour)} to ${hourLabel(hour + 1)}`;

/**
 * When in the week the play happens: one dot per weekday and hour, its area
 * growing with the active time in that hour. Pointing at an hour, tapping
 * it or moving to it with the arrow keys shows its time.
 */
export function WeekClock({ weekClock }: { weekClock: number[][] }) {
  const max = Math.max(1, ...weekClock.flat());
  const hours = weekClock[0]?.length ?? 0;
  const frame = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<Cell | null>(null);
  const [shown, setShown] = useState<{ cell: Cell; style: CSSProperties; byKeyboard: boolean } | null>(null);
  useCardDismissal(frame, shown !== null, () => setShown(null));
  const pointed = usePointedAt();
  // The keyboard starts at the hour played most, where the chart says most.
  const busiest = useMemo(() => {
    let best: Cell = { weekday: 0, hour: 0 };
    weekClock.forEach((row, weekday) =>
      row.forEach((ms, hour) => {
        if (ms > (weekClock[best.weekday]?.[best.hour] ?? 0)) best = { weekday, hour };
      }),
    );
    return best;
  }, [weekClock]);

  const show = (cell: Cell, byKeyboard: boolean, anchor?: Element | null) => {
    const target = anchor ?? document.getElementById(cellId(cell));
    if (!target || !frame.current) return;
    setShown({ cell, byKeyboard, style: cardPosition(target.getBoundingClientRect(), frame.current.getBoundingClientRect()) });
  };
  const moveTo = (cell: Cell) => {
    const clamped = {
      weekday: Math.min(Math.max(cell.weekday, 0), weekClock.length - 1),
      hour: Math.min(Math.max(cell.hour, 0), hours - 1),
    };
    setFocused(clamped);
    show(clamped, true);
  };

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const from = focused ?? busiest;
    const steps: Record<string, () => Cell> = {
      ArrowUp: () => ({ ...from, weekday: from.weekday - 1 }),
      ArrowDown: () => ({ ...from, weekday: from.weekday + 1 }),
      ArrowLeft: () => ({ ...from, hour: from.hour - 1 }),
      ArrowRight: () => ({ ...from, hour: from.hour + 1 }),
      Home: () => ({ ...from, hour: 0 }),
      End: () => ({ ...from, hour: hours - 1 }),
    };
    if (!steps[event.key]) return;
    event.preventDefault();
    moveTo(steps[event.key]());
  }

  const ringed = focused && shown?.byKeyboard ? cellId(focused) : null;
  const shownMs = shown ? (weekClock[shown.cell.weekday]?.[shown.cell.hour] ?? 0) : 0;

  return (
    // Capped, so in a wide window the dots and the chart stay in proportion.
    <div ref={frame} className="relative max-w-[48rem]">
      <div
        role="grid"
        aria-label="Active time by weekday and hour. Arrow keys move between the hours and the days."
        aria-activedescendant={focused ? cellId(focused) : undefined}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onFocus={(event) => {
          // A click or a tap focuses the grid too, and shows its hour by itself.
          if (event.currentTarget.matches(":focus-visible")) moveTo(focused ?? busiest);
        }}
        onBlur={() => setShown((current) => (current?.byKeyboard ? null : current))}
        onMouseLeave={() => {
          pointed.off();
          setShown((current) => (current?.byKeyboard ? current : null));
        }}
        className="grid gap-y-1 rounded-[3px] outline-none focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:ring-offset-4 focus-visible:ring-offset-ink"
        style={{ gridTemplateColumns: `auto repeat(${hours}, minmax(0, 1fr))` }}
      >
        {weekClock.map((row, weekday) => (
          <div key={weekday} role="row" className="contents">
            <span role="rowheader" aria-label={WEEKDAYS[weekday]} className="self-center pr-3 text-xs text-faint">
              {WEEKDAY_LABELS[weekday]}
            </span>
            {row.map((ms, hour) => {
              const cell = { weekday, hour };
              const size =
                ms > 0 ? WEEK_CLOCK_MIN_DOT_PERCENT + (100 - WEEK_CLOCK_MIN_DOT_PERCENT) * Math.sqrt(ms / max) : 0;
              return (
                // eslint-disable-next-line jsx-a11y-x/click-events-have-key-events, jsx-a11y-x/interactive-supports-focus -- the grid takes the focus and the keys and points at its cell
                <span
                  key={hour}
                  id={cellId(cell)}
                  role="gridcell"
                  aria-label={`${hourName(cell)}: ${ms > 0 ? `${formatHoursMinutes(ms)} active` : "no play"}`}
                  onMouseMove={(event) => pointed.onto(cellId(cell)) && show(cell, false, event.currentTarget)}
                  // A touch screen points by tapping.
                  onClick={(event) => show(cell, false, event.currentTarget)}
                  className={cn(
                    "flex aspect-square items-center justify-center rounded-[3px]",
                    cellId(cell) === ringed && "ring-2 ring-text ring-offset-1 ring-offset-ink",
                  )}
                >
                  {size > 0 ? (
                    <span className="rounded-full bg-accent" style={{ width: `${size}%`, height: `${size}%` }} />
                  ) : (
                    <span className="size-[3px] rounded-full bg-hairline" />
                  )}
                </span>
              );
            })}
          </div>
        ))}
        <div aria-hidden="true" className="contents">
          <span />
          {Array.from({ length: hours }, (_, hour) => (
            <span key={hour} className="mt-1 font-mono text-tick text-faint">
              {hour % JOURNAL_TICK_HOURS === 0 ? String(hour).padStart(2, "0") : ""}
            </span>
          ))}
        </div>
      </div>
      {shown && (
        <ChartCard style={shown.style}>
          <div className="text-xs font-medium text-faint">{hourName(shown.cell)}</div>
          <div className={cn("mt-1 tabular-nums", shownMs > 0 ? "text-row" : "text-sm text-soft")}>
            {shownMs > 0 ? `${formatHoursMinutes(shownMs)} active` : "Not played"}
          </div>
        </ChartCard>
      )}
    </div>
  );
}
