// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { EVENT_LOG_LIMIT } from "@/lib/constants";
import { formatIntegrityEventType, getIntegrityEventDetail } from "@/lib/integrity";
import { compareTimes, formatSessionStart } from "@/lib/time";
import type { SessionEvent } from "@/lib/types";
import { DEVICE } from "@/lib/platform";

/** The notable local events, which the core picks, for anyone who wants to check the record. */
export function EventLog({ events }: { events: SessionEvent[] }) {
  if (events.length === 0) return null;
  const shown = [...events]
    .sort((a, b) => compareTimes(b.event_time_wall, a.event_time_wall))
    .slice(0, EVENT_LOG_LIMIT);

  return (
    <details className="group border-t border-rule pt-4">
      <summary className="flex cursor-pointer list-none items-baseline justify-between text-sm text-faint hover:text-soft">
        <span>
          Event log, {events.length} entr{events.length === 1 ? "y" : "ies"}
        </span>
        <span className="text-xs group-open:hidden">Show</span>
        <span className="hidden text-xs group-open:inline">Hide</span>
      </summary>
      <p className="mt-3 text-ui text-faint">
        Every session keeps a hash-linked log on this {DEVICE}. It can reveal edits to the record, but it cannot
        prove there were none.
      </p>
      {/* In a narrow box the time and the kind share a line over the detail. */}
      <ul className="@container mt-2">
        {shown.map((event) => (
          <li
            key={event.id}
            className="flex flex-wrap items-baseline gap-x-5 gap-y-0.5 border-b border-rule py-2.5 text-ui @min-[520px]:flex-nowrap"
          >
            <span className="font-mono text-faint @min-[520px]:w-[20ch] @min-[520px]:shrink-0">
              {formatSessionStart(event.event_time_wall)}
            </span>
            <span className="text-soft @min-[520px]:w-40 @min-[520px]:shrink-0">
              {formatIntegrityEventType(event.event_type)}
            </span>
            <span className="min-w-0 basis-full text-faint @min-[520px]:basis-auto @min-[520px]:flex-1">
              {getIntegrityEventDetail(event)}
            </span>
          </li>
        ))}
      </ul>
    </details>
  );
}

