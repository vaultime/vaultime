// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { cn } from "@/lib/utils";

/** The light margin a QR code needs around it, in modules, as the standard asks. */
const QUIET_ZONE = 4;

/** A path that fills the dark modules of `rows`, a run of them in a row at a time. */
function qrPath(rows: string[]): string {
  return rows
    .flatMap((row, y) =>
      [...row.matchAll(/1+/g)].map((run) => `M${run.index} ${y}h${run[0].length}v1h-${run[0].length}z`),
    )
    .join("");
}

/** A QR code from the rows of its modules, `1` for a dark one, dark on light in every look. */
export function QrCode({ rows, label, className }: { rows: string[]; label: string; className?: string }) {
  const side = rows.length + 2 * QUIET_ZONE;
  return (
    <svg
      role="img"
      aria-label={label}
      viewBox={`${-QUIET_ZONE} ${-QUIET_ZONE} ${side} ${side}`}
      shapeRendering="crispEdges"
      className={cn("rounded-lg bg-code-light text-code-dark", className)}
    >
      <path d={qrPath(rows)} fill="currentColor" />
    </svg>
  );
}
