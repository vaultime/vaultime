// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { MarkSeal } from "@/components/marks/MarkSeal";
import { SHELF_SEAL_PX } from "@/components/marks/seal-sizes";
import { nextProgress, sealOfMilestone, shelfMarks, shelfWords } from "@/lib/marks";
import { formatHoursMinutes } from "@/lib/time";
import type { GameMilestones } from "@/lib/types";
import { cn } from "@/lib/utils";

/** Room above a seal, for the focus ring of its stop, in pixels. */
const SEAL_TOP_PX = 4;
/** The narrowest stop, in parts of its label's font size, which widens to its longest words. */
const STOP_MIN_EM = 8;
/** Room on either side of a stop's longest words, in parts of its label's font size. */
const STOP_SIDE_EM = 0.25;
/** How far the line through the seals fades out where it goes on past an edge. */
const FADE = "1rem";

/** One stop on the line of marks: its seal on the line, its words under it, each on one line. */
function Stop({
  to,
  first,
  last,
  dashedBefore = false,
  width,
  measure,
  children,
}: {
  to?: string;
  first: boolean;
  last: boolean;
  /** The way to the next hour mark, still ahead, is drawn dashed. */
  dashedBefore?: boolean;
  width: number | null;
  /** Takes the stop's words, which keep their own width, so every stop can take the widest. */
  measure: (words: HTMLElement | null) => (() => void) | undefined;
  children: ReactNode;
}) {
  const inner = "relative flex w-max flex-col items-center gap-1.5 rounded-lg px-1.5 pb-1.5 text-center whitespace-nowrap";
  return (
    <li className="relative flex shrink-0 snap-start justify-center" style={{ width: width ?? undefined, paddingTop: SEAL_TOP_PX }}>
      {/* The line the marks sit on, through the middle of each seal. */}
      {!first && (
        <span
          aria-hidden="true"
          className={cn(
            "absolute right-1/2 left-0",
            dashedBefore ? "border-t border-dashed border-hairline-strong" : "h-px bg-hairline-strong",
          )}
          style={{ top: SEAL_TOP_PX + SHELF_SEAL_PX / 2 }}
        />
      )}
      {!last && (
        <span
          aria-hidden="true"
          className="absolute right-0 left-1/2 h-px bg-hairline-strong"
          style={{ top: SEAL_TOP_PX + SHELF_SEAL_PX / 2 }}
        />
      )}
      {to ? (
        <Link
          ref={measure}
          to={to}
          className={cn(
            inner,
            "transition-colors hover:bg-glint/5 focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:outline-none",
          )}
        >
          {children}
        </Link>
      ) : (
        <div ref={measure} className={inner}>
          {children}
        </div>
      )}
    </li>
  );
}

/**
 * A game's marks over time on one line, the oldest first and its next hour
 * mark at the end, each with the day it fell on, which opens that day of the
 * journal. Every stop is as wide as the widest words, and where they do not
 * all fit, the stops share the width out so whole ones show: the line
 * scrolls a stop at a time, opens at its end with the newest, and the line
 * through the seals fades out where it goes on. It stays inside the page's
 * margins, unlike a strip of choices, so no stop shows in part.
 */
export function MarkShelf({ marks, color }: { marks: GameMilestones; color: string }) {
  const strip = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const words = useRef(new Set<HTMLElement>());
  const shown = shelfMarks(marks);
  const texts = shown.map((mark) => shelfWords(mark));
  const { next } = marks;
  const away = `${formatHoursMinutes(next.left_ms)} away`;
  const count = shown.length + 1;
  // The stops take the width of the widest words, measured again when their
  // shape changes, never as the way to the next mark counts down each minute
  // while the game runs: its figures keep their width, so only its length
  // and the next mark's hours change it.
  const shapeKey = [...texts.map((text) => `${text.title} ${text.detail}`), next.hours, away.length].join("|");
  const [stopPx, setStopPx] = useState<number | null>(null);
  // Which ends hide stops, so the line fades out there.
  const [hidden, setHidden] = useState({ start: false, end: false });

  const measure = useCallback((element: HTMLElement | null) => {
    if (!element) return;
    words.current.add(element);
    return () => {
      words.current.delete(element);
    };
  }, []);
  const edges = useCallback(() => {
    const box = strip.current;
    if (!box) return;
    const start = box.scrollLeft > 1;
    const end = box.scrollLeft + box.clientWidth < box.scrollWidth - 1;
    setHidden((was) => (was.start === start && was.end === end ? was : { start, end }));
  }, []);

  useLayoutEffect(() => {
    const box = strip.current;
    const ol = list.current;
    if (!box || !ol) return;
    const fit = () => {
      const pad = getComputedStyle(box);
      const room = box.clientWidth - parseFloat(pad.paddingLeft) - parseFloat(pad.paddingRight);
      const em = parseFloat(getComputedStyle(ol).fontSize);
      const widest = Math.max(0, ...[...words.current].map((each) => each.offsetWidth));
      const least = Math.max(STOP_MIN_EM * em, widest + 2 * STOP_SIDE_EM * em);
      const fits = Math.max(1, Math.floor(room / least));
      setStopPx(count > fits ? room / fits : least);
    };
    let gone = false;
    fit();
    // The words take their width once the fonts are in, where the page has fonts to wait for.
    void document.fonts?.ready.then(() => {
      if (!gone) fit();
    });
    const observer = new ResizeObserver(fit);
    observer.observe(box);
    return () => {
      gone = true;
      observer.disconnect();
    };
  }, [count, shapeKey]);

  useLayoutEffect(() => {
    const box = strip.current;
    if (!box || stopPx === null) return;
    box.scrollLeft = box.scrollWidth;
    edges();
  }, [stopPx, count, edges]);

  return (
    <section aria-labelledby="marks-title" className="flex flex-col gap-3">
      <h2 id="marks-title" className="font-display text-lg">
        Marks
      </h2>
      <div
        ref={strip}
        onScroll={edges}
        className="snap-x snap-mandatory overflow-x-auto"
        style={{
          // None while every stop shows, as a mask is drawn apart on every frame the page scrolls.
          maskImage:
            hidden.start || hidden.end
              ? `linear-gradient(to right, ${hidden.start ? `transparent, black ${FADE}` : "black"}, ${hidden.end ? `black calc(100% - ${FADE}), transparent` : "black"})`
              : undefined,
        }}
        data-layout-allow="sideways-scroll -- the marks scroll as a strip where they do not fit"
      >
        <ol ref={list} className="flex text-ui">
          {shown.map((mark, index) => {
            const text = texts[index];
            return (
              <Stop
                key={`${JSON.stringify(mark.what)}|${mark.session_id ?? ""}|${mark.day ?? ""}`}
                to={mark.day ? `/journal?day=${mark.day}` : undefined}
                first={index === 0}
                last={false}
                width={stopPx}
                measure={measure}
              >
                <MarkSeal of={sealOfMilestone(mark)} color={color} size={SHELF_SEAL_PX} />
                <span className="mt-0.5 text-ui leading-tight font-medium text-text">{text.title}</span>
                <span className="text-meta leading-tight text-faint tabular-nums">{text.detail}</span>
              </Stop>
            );
          })}
          <Stop first={shown.length === 0} last dashedBefore width={stopPx} measure={measure}>
            <MarkSeal of={{ kind: "next", hours: next.hours, progress: nextProgress(next) }} color={color} size={SHELF_SEAL_PX} />
            <span className="mt-0.5 text-ui leading-tight font-medium text-soft">
              <span className="sr-only">Next, </span>
              {next.hours.toLocaleString("en")} hours
            </span>
            <span className="text-meta leading-tight text-faint tabular-nums">{away}</span>
          </Stop>
        </ol>
      </div>
    </section>
  );
}
