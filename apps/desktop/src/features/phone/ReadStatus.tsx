// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Button } from "@/components/ui/button";
import { DEVICE } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { formatMomentOnDay } from "@/lib/time";
import { cn, logFailure } from "@/lib/utils";
import { ClockGuessNotice } from "./ClockGuessNotice";
import { PauseNotice } from "./PauseNotice";
import { RestrictedAccessNotice } from "./RestrictedAccessNotice";
import { useUsageStatus } from "./usage-status";

/** "20:14" or "Tue 23:40", up to when play is counted, in the type of times of day. */
function CountedUntil({ ms }: { ms: number }) {
  return <span className="font-mono">{formatMomentOnDay(new Date(ms))}</span>;
}

/**
 * Where the phone's count of play stands, in place of a live session, which
 * a phone never sees: up to when the usage history is read, or that Vaultime
 * may not read it yet, with the way to allow it, whether Android would stop
 * its daily copy, and play that may show twice after the clock was set while
 * Vaultime could not follow it.
 */
export function ReadStatus({ className }: { className?: string }) {
  const { access, countedUntilMs } = useUsageStatus();
  // Whether the player went to allow it, after which Android may have held it back.
  const [asked, setAsked] = useState(false);
  // A read may count play although the check of the access failed.
  if (access === null && countedUntilMs === null) return null;

  const ask = () => api.openUsageAccess().then(() => setAsked(true), logFailure("opening usage access"));

  return (
    <div className={cn("flex flex-wrap items-center gap-x-4 gap-y-2 text-ui text-soft", className)}>
      {access !== false ? (
        <p className="min-w-0 flex-1">
          {countedUntilMs === null ? (
            `Vaultime reads play on this ${DEVICE} from Android's usage history each time you open it.`
          ) : (
            <>
              Play on this {DEVICE} is counted up to <CountedUntil ms={countedUntilMs} />, from Android&apos;s usage history.
            </>
          )}
        </p>
      ) : (
        <>
          <p className="min-w-0 flex-1">Vaultime needs usage access to count play on this {DEVICE}.</p>
          <Button variant="outline" size="sm" onClick={() => void ask()}>
            Allow usage access
          </Button>
          {asked && <RestrictedAccessNotice className="basis-full" />}
        </>
      )}
      {access !== false && <PauseNotice className="basis-full" />}
      <ClockGuessNotice className="basis-full" />
    </div>
  );
}

/** The same in a few words, for the foot of the rail. */
export function ReadStatusLine() {
  const { access, countedUntilMs } = useUsageStatus();
  return (
    <span className="min-w-0 flex-1 truncate">
      {access === false ? (
        "No usage access"
      ) : countedUntilMs === null ? (
        "Counting play"
      ) : (
        <>
          Counted up to <CountedUntil ms={countedUntilMs} />
        </>
      )}
    </span>
  );
}
