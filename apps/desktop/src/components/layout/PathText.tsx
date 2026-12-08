// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Fragment } from "react";
import { cn } from "@/lib/utils";

/**
 * A path in the mono face that wraps after its separators, so a line ends
 * at a folder rather than a letter or two from the end of a name, and
 * inside a name only where one is wider than the line.
 */
export function PathText({ path, className }: { path: string; className?: string }) {
  const parts = path.split(/(?<=[\\/])/);
  return (
    <span className={cn("font-mono [overflow-wrap:anywhere]", className)}>
      {parts.map((part, index) => (
        <Fragment key={index}>
          {index > 0 && <wbr />}
          {part}
        </Fragment>
      ))}
    </span>
  );
}
