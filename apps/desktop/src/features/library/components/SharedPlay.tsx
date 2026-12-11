// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useLibrary } from "@/features/library/library-context";
import { pcName } from "@/lib/devices";
import { formatCalendarDay, formatMomentOnDay, isNearDay, parseVaultimeDate } from "@/lib/time";
import { cn } from "@/lib/utils";

/** "16:00" or "Tue 23:40" in the type of times of day, "3 Oct" or "3 Oct 2025" further away. */
function UpTo({ madeAt }: { madeAt: string }) {
  const moment = parseVaultimeDate(madeAt);
  const now = new Date();
  if (!isNearDay(moment, now)) return <>{formatCalendarDay(madeAt, now)}</>;
  return <span className="font-mono">{formatMomentOnDay(moment, now)}</span>;
}

/**
 * Up to when the play of each other device is here, a line each, as the
 * read status says it of a phone's own: by when its newest backup that came
 * in was made, on its own clock. A device whose backups never came in, as
 * one whose play only came along in another's, has none.
 */
export function SharedPlayLines({ className }: { className?: string }) {
  const { sharedPlay, devices } = useLibrary();
  if (sharedPlay.length === 0) return null;
  const lines = sharedPlay
    .map((shared) => ({ id: shared.device_id, name: pcName(devices, shared.device_id), madeAt: shared.made_at }))
    .sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
  return (
    <div className={cn("flex flex-col gap-y-1 text-ui text-soft", className)}>
      {lines.map((line) => (
        <p key={line.id} className="min-w-0">
          Play from {line.name} up to <UpTo madeAt={line.madeAt} />.
        </p>
      ))}
    </div>
  );
}
