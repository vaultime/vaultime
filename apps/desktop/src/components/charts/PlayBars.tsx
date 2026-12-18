// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type RefObject } from "react";
import { AXIS_LABEL_GAP_PX, CHART_MIN_BAR_PERCENT } from "@/lib/constants";
import { formatHoursMinutes } from "@/lib/time";
import { cn } from "@/lib/utils";
import { useCardDismissal } from "./card-dismissal";
import { usePointedAt } from "./pointed-at";
import { cardPosition } from "./play-card";
import { PlayCard } from "./PlayCard";

/** One column of a bar chart. */
export interface PlayPoint {
  key: string;
  /** Under the column, when the axis shows it. */
  label: string;
  /** At the top of the hover card, like "Tuesday, 29 September". */
  name: string;
  activeMs: number;
  idleMs: number;
  /** Where the axis names only some columns, whether it names this one, as each Monday. */
  mark?: boolean;
}

// The gaps between the columns, and between the names under them, so each
// name sits under its own column. They narrow first, so thirty bars keep a
// width on a phone.
const GAPS = "gap-0.5 @min-[400px]:gap-1 @min-[560px]:gap-2.5";

const hasPlay = (point: PlayPoint) => point.activeMs + point.idleMs > 0;

/**
 * Which names of the axis show, by their keys: the last always, then each
 * one back from it that stays clear of the one after it and inside the
 * axis, measured as the text is drawn, so a narrow box or a larger text
 * leaves names out instead of crowding them. Names left out keep their
 * place, so they measure the same.
 */
function useFittingNames(axis: RefObject<HTMLElement | null>, names: string): (key: string) => boolean {
  const [kept, setKept] = useState<string[] | null>(null);
  useLayoutEffect(() => {
    const box = axis.current;
    if (!box || !names) return;
    let gone = false;
    const measure = () => {
      if (gone) return;
      const edge = box.getBoundingClientRect();
      let limit = Infinity;
      const fit: string[] = [];
      for (const name of [...box.querySelectorAll<HTMLElement>("[data-name]")].reverse()) {
        const place = name.getBoundingClientRect();
        if (fit.length > 0 && (place.left < edge.left || place.right + AXIS_LABEL_GAP_PX > limit)) continue;
        fit.push(name.dataset.name ?? "");
        limit = place.left;
      }
      setKept((current) => (current?.join() === fit.join() ? current : fit));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(box);
    // The font may still be loading, and it sets different widths.
    void document.fonts?.ready.then(measure);
    return () => {
      gone = true;
      observer.disconnect();
    };
  }, [axis, names]);
  return (key) => kept === null || kept.includes(key);
}

/**
 * One column per point, active time in the accent with idle time stacked
 * on top, each in a faint slot of its own, so a column without play shows
 * too. Pointing at a column, or moving to it with the arrow keys, marks it
 * from top to bottom and shows its time. The axis names every column, or
 * only the marked ones, each under its own column as many as fit, and the
 * last. With `onOpenDay` a click, a tap or Enter opens a day with play.
 */
export function PlayBars({
  points,
  label,
  axis,
  lastLabel,
  empty,
  onOpenDay,
}: {
  points: PlayPoint[];
  /** What the chart shows, for screen readers. */
  label: string;
  axis: "all" | "marks";
  /** Replaces the last label, like "Today". */
  lastLabel?: string;
  /** Said when no column has time. */
  empty: string;
  /** Opens a day with play in the journal. */
  onOpenDay?: (point: PlayPoint) => void;
}) {
  const frame = useRef<HTMLDivElement>(null);
  const axisBox = useRef<HTMLElement>(null);
  const [focused, setFocused] = useState<number | null>(null);
  const [shown, setShown] = useState<{ index: number; style: CSSProperties; byKeyboard: boolean } | null>(null);
  useCardDismissal(frame, shown !== null, () => setShown(null));
  const pointed = usePointedAt();
  const max = Math.max(1, ...points.map((point) => point.activeMs + point.idleMs));
  const height = (ms: number) => `${Math.max(CHART_MIN_BAR_PERCENT, (ms / max) * 100)}%`;
  const nothing = !points.some(hasPlay);
  const last = points.length - 1;
  const labelAt = (index: number) => (index === last && lastLabel ? lastLabel : (points[index]?.label ?? ""));
  const named = axis === "marks" ? points.flatMap((point, index) => (point.mark || index === last ? [index] : [])) : [];
  const fits = useFittingNames(axisBox, named.map((index) => `${points[index].key} ${labelAt(index)}`).join("\n"));
  const cellId = (index: number) => `play-bars-${points[index]?.key}`;
  const opens = (index: number) => onOpenDay !== undefined && points[index] !== undefined && hasPlay(points[index]);

  const show = (index: number, byKeyboard: boolean, anchor?: Element | null) => {
    const column = anchor ?? document.getElementById(cellId(index));
    if (!column || !frame.current) return;
    setShown({ index, byKeyboard, style: cardPosition(column.getBoundingClientRect(), frame.current.getBoundingClientRect()) });
  };
  const moveTo = (index: number) => {
    const clamped = Math.min(Math.max(index, 0), last);
    setFocused(clamped);
    show(clamped, true);
  };

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const from = focused ?? last;
    const steps: Record<string, number> = { ArrowLeft: from - 1, ArrowRight: from + 1, Home: 0, End: last };
    if (event.key in steps) {
      event.preventDefault();
      moveTo(steps[event.key]);
    } else if ((event.key === "Enter" || event.key === " ") && opens(from)) {
      event.preventDefault();
      onOpenDay?.(points[from]);
    }
  }

  const point = shown ? points[shown.index] : null;
  const keys = onOpenDay
    ? "Arrow keys move between them, Enter opens a day with play in the journal."
    : "Arrow keys move between them.";
  return (
    <figure className="@container flex flex-col gap-2.5">
      <div ref={frame} className="relative">
        <div
          role="grid"
          aria-label={`${label}. ${keys}`}
          aria-activedescendant={focused === null ? undefined : cellId(focused)}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onFocus={(event) => {
            // A click focuses the chart too, and shows its column by itself.
            if (event.currentTarget.matches(":focus-visible")) moveTo(focused ?? last);
          }}
          onBlur={() => setShown((current) => (current?.byKeyboard ? null : current))}
          onMouseLeave={() => {
            pointed.off();
            setShown((current) => (current?.byKeyboard ? current : null));
          }}
          className={cn(
            "flex h-[132px] items-end rounded-[3px] border-b border-hairline outline-none focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:ring-offset-4 focus-visible:ring-offset-ink",
            GAPS,
            axis === "all" && "justify-center",
          )}
        >
          <div role="row" className="contents">
            {points.map((point, index) => (
              // eslint-disable-next-line jsx-a11y-x/click-events-have-key-events, jsx-a11y-x/interactive-supports-focus -- the grid takes the focus and the keys and points at its cell
              <div
                key={point.key}
                id={cellId(index)}
                role="gridcell"
                aria-label={`${point.name}, ${formatHoursMinutes(point.activeMs)} active, ${formatHoursMinutes(point.idleMs)} idle`}
                onMouseMove={(event) => pointed.onto(index) && show(index, false, event.currentTarget)}
                onClick={opens(index) ? () => onOpenDay?.(point) : undefined}
                className={cn(
                  "flex h-full min-w-0 flex-1 flex-col justify-end gap-0.5 rounded-[2px]",
                  shown?.index === index ? "bg-glint/11" : "bg-glint/4",
                  opens(index) && "cursor-pointer",
                  // A few years would make wide slabs, so columns stop at a bar's width.
                  axis === "all" && "max-w-16",
                )}
              >
                {point.idleMs > 0 && <span className="rounded-[2px] bg-idle" style={{ height: height(point.idleMs) }} />}
                {point.activeMs > 0 && (
                  <span className="rounded-[2px] bg-accent" style={{ height: height(point.activeMs) }} />
                )}
              </div>
            ))}
          </div>
        </div>
        {nothing && (
          <p className="pointer-events-none absolute inset-0 flex items-center justify-center text-sm text-faint">{empty}</p>
        )}
        {shown && point && (
          <PlayCard
            label={point.name}
            play={{
              runtimeMs: point.activeMs + point.idleMs,
              activeMs: point.activeMs,
              idleMs: point.idleMs,
              games: [],
            }}
            labelOf={() => ({ title: "", color: "" })}
            hint={
              opens(shown.index)
                ? shown.byKeyboard
                  ? "Enter opens this day in the journal"
                  : "Click to open this day in the journal"
                : undefined
            }
            style={shown.style}
          />
        )}
      </div>
      {axis === "all" ? (
        <figcaption aria-hidden="true" className="flex justify-center gap-2.5 text-fine text-faint tabular-nums">
          {points.map((point, index) => (
            <span key={point.key} className="min-w-0 max-w-16 flex-1 truncate text-center">
              {labelAt(index)}
            </span>
          ))}
        </figcaption>
      ) : (
        <figcaption
          ref={axisBox}
          aria-hidden="true"
          // A name near an edge may reach past it, which the measure leaves out.
          className={cn("grid overflow-x-clip text-fine whitespace-nowrap text-faint tabular-nums", GAPS)}
          style={{ gridTemplateColumns: `repeat(${points.length}, minmax(0, 1fr))` }}
        >
          {named.map((index) => (
            <span
              key={points[index].key}
              data-name={points[index].key}
              className={cn(
                "row-start-1",
                index === last ? "justify-self-end" : "justify-self-center",
                !fits(points[index].key) && "invisible",
              )}
              style={{ gridColumnStart: index + 1 }}
            >
              {labelAt(index)}
            </span>
          ))}
        </figcaption>
      )}
    </figure>
  );
}

/** The two colors of the bar charts, for a heading. */
export function ActiveIdleLegend() {
  return (
    <div className="flex gap-4 text-xs text-faint">
      <span className="flex items-center gap-1.5">
        <span className="size-2.5 rounded-[2px] bg-accent" />
        Active
      </span>
      <span className="flex items-center gap-1.5">
        <span className="size-2.5 rounded-[2px] bg-idle" />
        Idle
      </span>
    </div>
  );
}
