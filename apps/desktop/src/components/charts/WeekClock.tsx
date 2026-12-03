// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { JOURNAL_TICK_HOURS, WEEK_CLOCK_MIN_DOT_PERCENT } from "@/lib/constants";
import { formatClockTime, formatHoursMinutes } from "@/lib/time";

const WEEKDAYS = ["Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays", "Sundays"];
const WEEKDAY_LABELS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

const hourLabel = (hour: number) => formatClockTime(new Date(2000, 0, 1, hour));

/**
 * When in the week the play happens: one dot per weekday and hour, its area
 * growing with the active time in that hour.
 */
export function WeekClock({ weekClock }: { weekClock: number[][] }) {
  const max = Math.max(1, ...weekClock.flat());
  const hours = weekClock[0]?.length ?? 0;

  return (
    // Each dot is a picture of its own, so a screen reader reads its time.
    // Capped, so in a wide window the dots and the chart stay in proportion.
    <div
      role="group"
      aria-label="Active time by weekday and hour"
      className="grid max-w-[48rem] gap-y-1"
      style={{ gridTemplateColumns: `auto repeat(${hours}, minmax(0, 1fr))` }}
    >
      {weekClock.map((row, weekday) => [
        <span key={`label-${weekday}`} className="self-center pr-3 text-xs text-faint">
          {WEEKDAY_LABELS[weekday]}
        </span>,
        ...row.map((ms, hour) => {
          const size =
            ms > 0 ? WEEK_CLOCK_MIN_DOT_PERCENT + (100 - WEEK_CLOCK_MIN_DOT_PERCENT) * Math.sqrt(ms / max) : 0;
          const label = `${WEEKDAYS[weekday]} ${hourLabel(hour)} to ${hourLabel(hour + 1)}: ${ms > 0 ? `${formatHoursMinutes(ms)} active` : "no play"}`;
          return (
            <span
              key={`${weekday}-${hour}`}
              role="img"
              aria-label={label}
              title={label}
              className="flex aspect-square items-center justify-center"
            >
              {size > 0 ? (
                <span className="rounded-full bg-accent" style={{ width: `${size}%`, height: `${size}%` }} />
              ) : (
                <span className="size-[3px] rounded-full bg-hairline" />
              )}
            </span>
          );
        }),
      ])}
      <span />
      {Array.from({ length: hours }, (_, hour) => (
        <span key={`tick-${hour}`} aria-hidden="true" className="mt-1 font-mono text-tick text-faint">
          {hour % JOURNAL_TICK_HOURS === 0 ? String(hour).padStart(2, "0") : ""}
        </span>
      ))}
    </div>
  );
}
