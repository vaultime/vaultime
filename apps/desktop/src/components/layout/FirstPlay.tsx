// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useRef, type ReactNode } from "react";
import { useNavigate } from "react-router";
import { Button } from "@/components/ui/button";
import { DAYS_PER_WEEK, HEATMAP_MONTHS_BELOW_PX, MONTHS_PER_YEAR } from "@/lib/constants";
import { CAN, DEVICE } from "@/lib/platform";
import { calendarDaysAgo, formatDate, startOfDay, startOfWeek, weekdayOf } from "@/lib/time";
import { useTextWidth } from "@/lib/use-width";
import { cn } from "@/lib/utils";

/**
 * How the games of the library come to count: from their start on a
 * desktop, which sees them run, from the usage history on a phone.
 */
export function HowPlayCounts() {
  return CAN.trackLive
    ? "Start a game of your library however you usually do, and the clock starts on its own."
    : `Vaultime counts your games from the usage history of this ${DEVICE}.`;
}

/**
 * What a page of play shows before the first session: what fills it, a way
 * to find the games, and the shape the page takes, empty but for today.
 */
export function FirstPlay({
  shape,
  title,
  hasGames,
  children,
}: {
  /** A week of days as the journal shows it, or the year's days as the stats do. */
  shape: "week" | "year";
  title: string;
  /** Whether the library has games, which then only need playing. */
  hasGames: boolean;
  /** What fills the page. */
  children: ReactNode;
}) {
  const navigate = useNavigate();
  return (
    <section aria-label={title} className="panel mx-(--gutter) mt-8 overflow-hidden rounded-2xl">
      <div className="flex flex-col items-start px-4 pt-6 pb-6 sm:px-6">
        <h2 className="font-display text-lg leading-tight">{title}</h2>
        <p className="font-prose mt-2 max-w-[calc(600px*var(--body-growth))] text-lead leading-[1.45] text-pretty text-soft">
          {children}{" "}
          {hasGames ? <HowPlayCounts /> : "Find your games first, and Vaultime keeps time for them from then on."}
        </p>
        <div className="mt-5 flex flex-wrap gap-2.5">
          <Button onClick={() => void navigate("/library?discover=1")}>Discover games</Button>
          {CAN.useFiles && (
            <Button variant="outline" onClick={() => void navigate("/library?add=1")}>
              Add a game
            </Button>
          )}
        </div>
      </div>
      <div aria-hidden="true" className="border-t border-rule bg-scrim/20 px-4 pt-5 pb-6 sm:px-6">
        {shape === "week" ? <EmptyWeek /> : <EmptyYear />}
      </div>
    </section>
  );
}

/** The days of this week, each with an empty track for its play, today marked. */
function EmptyWeek() {
  const today = startOfDay(new Date());
  const monday = startOfWeek(today);
  return (
    // Short names where each day has room for them, else their first letters.
    <div className="@container grid grid-cols-7 gap-2">
      {Array.from({ length: DAYS_PER_WEEK }, (_, index) => {
        const day = startOfDay(monday, index);
        const isToday = index === weekdayOf(today);
        return (
          <div key={index} className="flex min-w-0 flex-col gap-2">
            <span className={cn("text-meta", isToday ? "text-accent" : "text-faint")}>
              <span className="@max-[30em]:hidden">{isToday ? "Today" : formatDate(day, { weekday: "short" })}</span>
              <span className="@min-[30em]:hidden">{formatDate(day, { weekday: "narrow" })}</span>
            </span>
            <div
              className={cn(
                "h-20 rounded-md bg-glint/4 ring-1 ring-glint/7 ring-inset",
                isToday && "bg-accent/6 ring-accent/45",
              )}
            />
          </div>
        );
      })}
    </div>
  );
}

/**
 * The days of this year as squares, today marked: a column a week under its
 * month, or in a narrow box twelve month calendars, as the year's heatmap
 * shows them once there is play.
 */
function EmptyYear() {
  const box = useRef<HTMLDivElement>(null);
  const byMonth = useTextWidth(box) < HEATMAP_MONTHS_BELOW_PX;
  const today = startOfDay(new Date());
  return (
    <div ref={box} className="@container max-w-[calc(760px*var(--body-growth))]">
      {byMonth ? <EmptyMonths today={today} /> : <EmptyWeeks today={today} />}
    </div>
  );
}

/** The year as twelve month calendars, a week to a row. */
function EmptyMonths({ today }: { today: Date }) {
  const year = today.getFullYear();
  return (
    <div className="grid grid-cols-3 gap-x-4 gap-y-3 @min-[420px]:grid-cols-4">
      {Array.from({ length: MONTHS_PER_YEAR }, (_, month) => {
        const first = new Date(year, month, 1);
        // Empty squares before the first, so each day sits under its weekday.
        const lead = weekdayOf(first);
        const length = new Date(year, month + 1, 0).getDate();
        return (
          <div key={month} className="flex min-w-0 flex-col gap-1.5">
            <span className="truncate text-meta text-faint">{formatDate(first, { month: "short" })}</span>
            <div className="grid grid-cols-7 gap-[2px]">
              {Array.from({ length: lead + length }, (_, index) => {
                const date = index - lead + 1;
                return (
                  <div
                    key={index}
                    className={cn(
                      "aspect-square rounded-[2px] bg-glint/6",
                      index < lead && "invisible",
                      month === today.getMonth() && date === today.getDate() && "bg-accent/70",
                    )}
                  />
                );
              })}
            </div>
          </div>
        );
      })}
    </div>
  );
}

/** The year as a row of weeks, a column a week under its month. */
function EmptyWeeks({ today }: { today: Date }) {
  const year = today.getFullYear();
  const firstMonday = startOfWeek(new Date(year, 0, 1));
  const at = (day: Date) => calendarDaysAgo(firstMonday, day);
  const weeks = Math.floor(at(new Date(year, 11, 31)) / DAYS_PER_WEEK) + 1;
  const [first, last, now] = [at(new Date(year, 0, 1)), at(new Date(year, 11, 31)), at(today)];
  const columns = { gridTemplateColumns: `repeat(${weeks}, minmax(0, 1fr))` };
  return (
    <div className="flex flex-col gap-1.5">
      <div className="grid text-meta text-faint" style={columns}>
        {Array.from({ length: MONTHS_PER_YEAR }, (_, month) => (
          <span
            key={month}
            className="truncate"
            style={{ gridColumnStart: Math.floor(at(new Date(year, month, 1)) / DAYS_PER_WEEK) + 1, gridColumnEnd: "span 4" }}
          >
            {formatDate(new Date(year, month, 1), { month: "narrow" })}
          </span>
        ))}
      </div>
      <div className="grid grid-flow-col grid-rows-7 gap-[3px]" style={columns}>
        {Array.from({ length: weeks * DAYS_PER_WEEK }, (_, index) => (
          <div
            key={index}
            className={cn(
              "aspect-square rounded-[2px] bg-glint/6",
              index === now && "bg-accent/70",
              (index < first || index > last) && "invisible",
            )}
          />
        ))}
      </div>
    </div>
  );
}
