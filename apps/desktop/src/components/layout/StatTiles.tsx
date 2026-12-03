// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { cn } from "@/lib/utils";

export interface StatTile {
  label: string;
  value: string;
  note: string;
  /** Shows the value in the accent. */
  accent?: boolean;
}

// Hairlines and padding per cell, for one column, two from 17em on and four
// from 46em on, as in a window from 1024px. The cells at the sides take the
// page's gutter, so every hairline runs to the edge.
const CELL_BORDERS = [
  "border-b px-(--gutter) @min-[17em]:border-r @min-[17em]:pr-6 @min-[46em]:border-b-0",
  "border-b px-(--gutter) @min-[17em]:pl-6 @min-[46em]:border-b-0 @min-[46em]:border-r @min-[46em]:pr-6",
  "border-b px-(--gutter) @min-[17em]:border-r @min-[17em]:border-b-0 @min-[17em]:pr-6 @min-[46em]:pl-6",
  "px-(--gutter) @min-[17em]:pl-6",
];

/** "17h 06m" with the units smaller than the figures, so the number reads first. */
export function Figures({ text }: { text: string }) {
  return text.split(/(\d[\d.,]*)/).map((part, index) => {
    const unit = part.trim();
    if (/^\d/.test(part) || !unit) return part.trim() ? <span key={index}>{part}</span> : null;
    return (
      <span
        key={index}
        // A word like days stands apart, a letter like h sits close.
        className={cn("mr-[0.22em] text-[max(0.62em,var(--text-fine))] font-medium tracking-normal opacity-75", unit.length > 1 ? "ml-[0.2em]" : "ml-[0.06em]")}
      >
        {unit}
      </span>
    );
  });
}

/**
 * Four numbers in a row, separated by hairlines: two a row in a narrow box,
 * and one where a phone's larger text leaves no room for two. The labels,
 * figures and notes of a row share their lines, so a label that wraps keeps
 * the figures level.
 */
export function StatTiles({ label, tiles }: { label: string; tiles: StatTile[] }) {
  return (
    <div className="@container">
      <section aria-label={label} className="grid grid-cols-1 border-b border-rule @min-[17em]:grid-cols-2 @min-[46em]:grid-cols-4">
        {tiles.map((tile, index) => (
          <div key={tile.label} className={cn("row-span-3 grid min-w-0 grid-rows-subgrid border-rule py-6", CELL_BORDERS[index])}>
            <div className="label-small self-end">{tile.label}</div>
            <div
              className={cn(
                "mt-2 text-[clamp(calc(22px*var(--display-growth)),calc(2.2vw*var(--display-growth)),calc(28px*var(--display-growth)))] font-semibold tracking-[-0.01em] tabular-nums",
                tile.accent && "text-accent",
              )}
            >
              <Figures text={tile.value} />
            </div>
            <div className="mt-1.5 line-clamp-2 text-ui text-pretty text-faint">{tile.note}</div>
          </div>
        ))}
      </section>
    </div>
  );
}
