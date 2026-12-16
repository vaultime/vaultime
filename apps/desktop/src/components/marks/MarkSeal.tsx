// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Flag, Footprints, History, Hourglass, type LucideIcon } from "lucide-react";
import type { SealOf } from "@/lib/marks";
import { SEAL_TICKS_MIN_PX } from "./seal-sizes";

const GLYPHS: Partial<Record<SealOf["kind"], LucideIcon>> = {
  first: Footprints,
  back: History,
  finished: Flag,
  longest_year: Hourglass,
  longest_game: Hourglass,
  longest_week: Hourglass,
};

// The drawing is 48 units wide, its middle at 24.
const MIDDLE = 24;
/** The ring's radius and the dial's ticks inside it, in units of the drawing. */
const RING_R = 21;
const TICK_FROM_R = 16.2;
const TICK_TO_R = 18.4;
const TICKS = 12;
/** A glyph's box, in units of the drawing. Its icons are drawn centered in their box. */
const GLYPH_UNITS = 20;
/**
 * The ink of the seal's figures, Mona Sans bold at its narrowest width with
 * figures of one width, in parts of the font size, measured: from the
 * baseline up to the top of the figures, and down to the bottom of the round
 * ones. The number sits on the middle of that ink, not of its line.
 */
const FIGURE_TOP_EM = 0.73;
const FIGURE_BOTTOM_EM = 0.01;
/** The width of each figure, in parts of the font size, measured. */
const FIGURE_ADVANCE_EM = 0.467;
/**
 * The radius the corners of a number may reach, in units of the drawing:
 * inside the dial's ticks where it has them, inside the ring where not.
 */
const NUMBER_REACH_WITH_TICKS = 15.2;
const NUMBER_REACH_ALONE = 17.5;
/**
 * The largest font size of a number, in units of the drawing, so "10" does
 * not fill the seal: smaller inside a dial, which its ticks crowd, larger in
 * a small seal without them, so three figures read at the journal's size.
 */
const NUMBER_MAX_WITH_TICKS = 16.5;
const NUMBER_MAX_ALONE = 19;
/** The fill of a seal, a faint wash of its color. */
const FILL_OPACITY = 0.14;
/** The ring and ticks of the quietest seal, the week's longest session, and the ticks of every dial. */
const QUIET_OPACITY = 0.55;
/** The ticks of the next hour mark, whose way is still ahead. */
const AHEAD_OPACITY = 0.5;
/** The ring of a seal, and the thicker way done to the next hour mark, in units of the drawing. */
const RING_STROKE = 1.8;
const WAY_STROKE = 2.4;
/** The dial's ticks, thinner than the ring, in units of the drawing. */
const TICK_STROKE = 1.1;
/** The lines of a glyph, in units of its icon's own box of 24. */
const GLYPH_STROKE = 1.9;

/** The font size that keeps a number of `digits` figures inside the ring, in units of the drawing. */
function numberUnits(digits: number, ticks: boolean): number {
  const halfWidth = (digits * FIGURE_ADVANCE_EM) / 2;
  const halfHeight = (FIGURE_TOP_EM + FIGURE_BOTTOM_EM) / 2;
  const reach = ticks ? NUMBER_REACH_WITH_TICKS : NUMBER_REACH_ALONE;
  return Math.min(ticks ? NUMBER_MAX_WITH_TICKS : NUMBER_MAX_ALONE, reach / Math.hypot(halfWidth, halfHeight));
}

/**
 * A mark as a seal: a dial in the game's mark color with the hours inside,
 * or a glyph for the other kinds, the week's longest the quietest, a thin
 * ring without fill. The next hour mark is the same dial, faint, with the
 * way done drawn from the top in the game's color. A drawing, so it keeps
 * its size, and what it says stands in words beside it. The number sits on the middle of its ink and
 * a glyph on the middle of its box, so both sit in the middle of the ring
 * at every size, which the layout check measures.
 */
export function MarkSeal({ of, color, size }: { of: SealOf; color: string; size: number }) {
  const quiet = of.kind === "longest_week";
  const next = of.kind === "next";
  const ticks = size >= SEAL_TICKS_MIN_PX;
  const Glyph = GLYPHS[of.kind];
  const hours = of.kind === "hours" || of.kind === "next" ? String(of.hours) : null;
  const fontUnits = hours ? numberUnits(hours.length, ticks) : 0;
  const around = 2 * Math.PI * RING_R;
  return (
    <svg viewBox="0 0 48 48" width={size} height={size} aria-hidden="true" data-seal className="block shrink-0 overflow-visible">
      {!quiet && !next && <circle cx={MIDDLE} cy={MIDDLE} r={RING_R} fill={color} fillOpacity={FILL_OPACITY} />}
      {ticks &&
        Array.from({ length: TICKS }, (_, index) => {
          const angle = (index / TICKS) * 2 * Math.PI;
          return (
            <line
              key={index}
              x1={MIDDLE + TICK_FROM_R * Math.cos(angle)}
              y1={MIDDLE + TICK_FROM_R * Math.sin(angle)}
              x2={MIDDLE + TICK_TO_R * Math.cos(angle)}
              y2={MIDDLE + TICK_TO_R * Math.sin(angle)}
              stroke={next ? "var(--faint)" : color}
              strokeOpacity={next ? AHEAD_OPACITY : QUIET_OPACITY}
              strokeWidth={TICK_STROKE}
              strokeLinecap="round"
            />
          );
        })}
      {next ? (
        <>
          <circle data-seal-ring cx={MIDDLE} cy={MIDDLE} r={RING_R} fill="none" strokeWidth={RING_STROKE} className="stroke-glint/12" />
          {/* The way done, from the top of the ring. */}
          <circle
            cx={MIDDLE}
            cy={MIDDLE}
            r={RING_R}
            fill="none"
            stroke={color}
            strokeWidth={WAY_STROKE}
            strokeLinecap="round"
            strokeDasharray={around}
            strokeDashoffset={around * (1 - of.progress)}
            transform={`rotate(-90 ${MIDDLE} ${MIDDLE})`}
          />
        </>
      ) : (
        <circle
          data-seal-ring
          cx={MIDDLE}
          cy={MIDDLE}
          r={RING_R}
          fill="none"
          stroke={color}
          strokeOpacity={quiet ? QUIET_OPACITY : 1}
          strokeWidth={RING_STROKE}
        />
      )}
      {hours !== null ? (
        <text
          data-seal-number
          x={MIDDLE}
          y={MIDDLE + ((FIGURE_TOP_EM - FIGURE_BOTTOM_EM) / 2) * fontUnits}
          textAnchor="middle"
          fontSize={fontUnits}
          fill={next ? "var(--soft)" : "var(--text)"}
          style={{
            fontFamily: "var(--font-display)",
            fontWeight: 700,
            fontStretch: "75%",
            fontVariantNumeric: "tabular-nums",
            letterSpacing: 0,
          }}
        >
          {hours}
        </text>
      ) : (
        Glyph && (
          <Glyph x={MIDDLE - GLYPH_UNITS / 2} y={MIDDLE - GLYPH_UNITS / 2} size={GLYPH_UNITS} color={color} strokeWidth={GLYPH_STROKE} />
        )
      )}
    </svg>
  );
}
