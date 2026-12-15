// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ComponentProps, CSSProperties, ReactNode } from "react";
import { cn } from "@/lib/utils";

/**
 * A row of the journal or of a game's sessions: when it was, a cover or a
 * mark, the sentence with what it says, and a badge with its tools. In a box
 * under 36em, 576px at the default text size and more as a phone's text
 * grows, the time and the badge go on a line over the sentence and the cover
 * sits beside it, so the sentence keeps room to read: in one row the time,
 * the cover and the badge take about 340px of it.
 */
export function EntryRow({
  when,
  whenStyle,
  lead,
  aside,
  className,
  children,
  ...article
}: {
  when: ReactNode;
  /** The color of the time while the entry is pointed at from elsewhere. */
  whenStyle?: CSSProperties;
  /** A cover or a mark before the sentence. */
  lead?: ReactNode;
  /** The trust badge and the tools, at the end. */
  aside?: ReactNode;
  children: ReactNode;
} & Omit<ComponentProps<"article">, "children">) {
  return (
    // Its breakpoints follow a phone's larger text but never drop below their width at the default size.
    <div className="@container text-[max(1rem,var(--text-base))]">
      <article
        {...article}
        className={cn(
          "grid grid-cols-[auto_minmax(0,1fr)_auto] items-baseline gap-x-3 gap-y-2 @min-[36em]:flex @min-[36em]:gap-5",
          className,
        )}
      >
        <span
          style={whenStyle}
          // Breaks where it must, as beside the badge and the tools at a phone's largest text.
          className="col-span-2 font-mono text-ui text-faint transition-colors [overflow-wrap:anywhere] @min-[36em]:w-[20ch] @min-[36em]:shrink-0"
        >
          {when}
        </span>
        {lead && <span className="row-start-2 self-start @min-[36em]:contents">{lead}</span>}
        <div className={cn("row-start-2 min-w-0 @min-[36em]:flex-1", lead ? "col-span-2 col-start-2" : "col-span-3")}>
          {children}
        </div>
        {aside && (
          <div className="col-start-3 row-start-1 flex items-center gap-1 justify-self-end @min-[36em]:shrink-0 @min-[36em]:flex-col @min-[36em]:items-end">
            {aside}
          </div>
        )}
      </article>
    </div>
  );
}
