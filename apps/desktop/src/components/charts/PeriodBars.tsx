// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useRef, useState, type CSSProperties } from "react";
import { CHART_MIN_BAR_PERCENT, PERIOD_MIN_PLAYED_MS } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { cn } from "@/lib/utils";
import { cardPosition, describePlay, type GameLabel } from "./play-card";
import { useCardDismissal } from "./card-dismissal";
import { usePointedAt } from "./pointed-at";
import { PlayCard } from "./PlayCard";

/** A column, which a bar that opens fills as a button. */
const COLUMN =
  "flex h-full w-full min-w-0 flex-1 flex-col justify-end gap-0.5 rounded-[2px] outline-none focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:ring-offset-2 focus-visible:ring-offset-ink";

/** A month or a year on the bars, with its short name under it and its long one for the card. */
export interface PeriodColumn {
  short: string;
  /** A shorter name for a narrow chart, like the first letter of a month. */
  narrow?: string;
  long: string;
  play: BucketPlay;
}

/**
 * One column per month or year, active time in the accent with idle time
 * stacked on top. Pointing at a column, or tabbing to it, shows what was
 * played. With `onOpen`, a column with a minute played or more is a button
 * that opens it, as a month with less tells of nothing.
 */
export function PeriodBars({
  columns,
  label,
  labelOf,
  onOpen,
  openHints,
}: {
  columns: PeriodColumn[];
  /** What the columns are, for screen readers: "Active and idle time for each month of 2026". */
  label: string;
  labelOf: (gameId: string) => GameLabel;
  /** Opens the column at `index`, one with a minute played or more. */
  onOpen?: (index: number) => void;
  /** What a click and Enter on such a column do, for its card: "Click to open this month". */
  openHints?: { click: string; key: string };
}) {
  const frame = useRef<HTMLDivElement>(null);
  const [shown, setShown] = useState<{ index: number; style: CSSProperties; byKeyboard: boolean } | null>(null);
  useCardDismissal(frame, shown !== null, () => setShown(null));
  const pointed = usePointedAt();
  const totals = columns.map((column) => column.play.activeMs + column.play.idleMs);
  const max = Math.max(1, ...totals);
  const busiest = totals.indexOf(Math.max(...totals));
  const height = (ms: number) => `${Math.max(CHART_MIN_BAR_PERCENT, (ms / max) * 100)}%`;
  const show = (index: number, column: Element, byKeyboard: boolean) => {
    if (!frame.current) return;
    const style = cardPosition(column.getBoundingClientRect(), frame.current.getBoundingClientRect());
    setShown({ index, style, byKeyboard });
  };
  // A column without play has nothing to open.
  const opens = (index: number) => onOpen !== undefined && columns[index].play.runtimeMs >= PERIOD_MIN_PLAYED_MS;
  const hintOf = (index: number, byKeyboard: boolean) =>
    opens(index) ? (byKeyboard ? openHints?.key : openHints?.click) : undefined;

  return (
    <figure className="@container flex flex-col gap-2.5">
      <div ref={frame} className="relative">
        <ol
          aria-label={label}
          onMouseLeave={() => {
            pointed.off();
            setShown(null);
          }}
          className="flex h-[150px] items-end gap-2.5 border-b border-hairline"
          data-layout-allow="small-target -- a bar is as narrow as its column on a phone, takes touches as tall as the chart and only on itself, and Month with its steps reaches every month too"
        >
          {columns.map(({ long, play: month }, index) => {
            const label = [describePlay(long, month, labelOf), hintOf(index, true)].filter(Boolean).join(". ");
            const bars = (
              <>
                {month.idleMs > 0 && <span className="rounded-[2px] bg-idle" style={{ height: height(month.idleMs) }} />}
                {month.activeMs > 0 && (
                  <span className="rounded-[2px] bg-accent" style={{ height: height(month.activeMs) }} />
                )}
              </>
            );
            return opens(index) ? (
              <li key={long} className="flex h-full min-w-0 flex-1">
                <button
                  type="button"
                  aria-label={label}
                  onMouseMove={(event) => pointed.onto(index) && show(index, event.currentTarget, false)}
                  onFocus={(event) => show(index, event.currentTarget, event.currentTarget.matches(":focus-visible"))}
                  onBlur={() => setShown(null)}
                  onClick={() => onOpen?.(index)}
                  // A touch lands on the bar it is on, never on the one beside it.
                  className={cn(COLUMN, "cursor-pointer after:inset-x-0")}
                >
                  {bars}
                </button>
              </li>
            ) : (
              <li
                key={long}
                // eslint-disable-next-line jsx-a11y-x/no-noninteractive-tabindex -- focus shows the numbers of the bar, as pointing does
                tabIndex={0}
                aria-label={label}
                onMouseMove={(event) => pointed.onto(index) && show(index, event.currentTarget, false)}
                onFocus={(event) => show(index, event.currentTarget, event.currentTarget.matches(":focus-visible"))}
                onBlur={() => setShown(null)}
                className={COLUMN}
              >
                {bars}
              </li>
            );
          })}
        </ol>
        {shown && (
          <PlayCard
            label={columns[shown.index].long}
            play={columns[shown.index].play}
            labelOf={labelOf}
            hint={hintOf(shown.index, shown.byKeyboard)}
            style={shown.style}
          />
        )}
      </div>
      <figcaption aria-hidden="true" className="@container flex gap-2.5 text-fine text-faint tabular-nums">
        {columns.map(({ short, narrow, long }, index) => (
          <span
            key={long}
            className={cn("min-w-0 flex-1 text-center", index === busiest && totals[index] > 0 && "text-text")}
          >
            {/* Twelve short names need about 360px at the default text size, 32.75em of their own. */}
            <span className={cn(narrow && "@max-[32.75em]:hidden")}>{short}</span>
            {narrow && <span className="hidden @max-[32.75em]:inline">{narrow}</span>}
          </span>
        ))}
      </figcaption>
    </figure>
  );
}
