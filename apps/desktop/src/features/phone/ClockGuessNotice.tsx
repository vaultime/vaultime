// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Button } from "@/components/ui/button";
import { DEVICE } from "@/lib/platform";
import { hideClockGuess } from "@/lib/tauri";
import { cn, logFailure } from "@/lib/utils";
import { guessedDays, noteUsage, useUsageStatus } from "./usage-status";

/**
 * That the clock may have been set while Vaultime could not follow it, as
 * while it was force stopped, so play on the days named may show twice,
 * where a read wrote play whose times the clock log could not tell. It
 * stays until the player hides it, and comes back for play a read named
 * since it showed.
 */
export function ClockGuessNotice({ className }: { className?: string }) {
  const { clockGuess } = useUsageStatus();
  if (!clockGuess) return null;

  const hide = () =>
    hideClockGuess(clockGuess).then(
      (left) => noteUsage({ clockGuess: left }),
      logFailure("hiding the line about the clock"),
    );

  return (
    <div className={cn("flex flex-wrap items-center gap-x-4 gap-y-2 text-ui text-soft", className)}>
      <p className="min-w-0 flex-1 basis-60">
        This {DEVICE}&apos;s clock may have been set while Vaultime could not follow it, so play{" "}
        {guessedDays(clockGuess.plays)} may show twice. Check those days in the journal.
      </p>
      <Button variant="ghost" size="sm" aria-label="Hide the line about the clock" onClick={() => void hide()}>
        Hide
      </Button>
    </div>
  );
}
