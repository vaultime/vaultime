// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ComponentProps, CSSProperties, ReactNode } from "react";
import { cn } from "@/lib/utils";

/**
 * A row of the journal or of a game's sessions: when it was, a cover or a
 * mark, the sentence with what it says, and a badge with its tools. In a box
 * under 480px the time and the badge go on a line over the sentence and the
 * cover sits beside it, so the sentence keeps room to read.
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
    <div className="@container">
      <article
        {...article}
        className={cn(
          "grid grid-cols-[auto_minmax(0,1fr)_auto] items-baseline gap-x-3 gap-y-2 @min-[480px]:flex @min-[480px]:gap-5",
          className,
        )}
      >
        <span
          style={whenStyle}
          className="col-span-2 font-mono text-ui text-faint transition-colors @min-[480px]:w-[20ch] @min-[480px]:shrink-0"
        >
          {when}
        </span>
        {lead && <span className="row-start-2 self-start @min-[480px]:contents">{lead}</span>}
        <div className={cn("row-start-2 min-w-0 @min-[480px]:flex-1", lead ? "col-span-2 col-start-2" : "col-span-3")}>
          {children}
        </div>
        {aside && (
          <div className="col-start-3 row-start-1 flex items-center gap-1 justify-self-end @min-[480px]:shrink-0 @min-[480px]:flex-col @min-[480px]:items-end">
            {aside}
          </div>
        )}
      </article>
    </div>
  );
}
