// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { useSettings } from "@/features/settings/settings-context";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import { usePageVisible } from "@/lib/use-page-visible";
import { cn, logFailure } from "@/lib/utils";

/**
 * That Android may pause Vaultime once it stays unopened for months, which
 * would stop its daily copy of the usage history, with the way to the
 * switch. Shown only while Android says it would, and asked again each time
 * Vaultime comes back, as from that switch. Some phones never pause apps
 * although Android says so and hide the switch, so the player may hide the
 * line for good.
 */
export function PauseNotice({ className }: { className?: string }) {
  const visible = usePageVisible();
  const { get, save } = useSettings();
  const hidden = get(SETTINGS.pauseNoticeHidden);
  const [pauses, setPauses] = useState(false);

  useEffect(() => {
    if (!visible || hidden) return;
    let cancelled = false;
    api.pausesWhenUnused().then(
      (answer) => !cancelled && setPauses(answer === true),
      logFailure("checking whether Android pauses Vaultime"),
    );
    return () => {
      cancelled = true;
    };
  }, [visible, hidden]);

  if (!pauses || hidden) return null;
  return (
    <div className={cn("flex flex-wrap items-center gap-x-4 gap-y-2 text-ui text-soft", className)}>
      <p className="min-w-0 flex-1 basis-60">
        Android may pause apps left unopened for a few months. That would stop Vaultime&apos;s daily copy of the usage
        history, which Android keeps only about ten days. Turn off pausing for Vaultime to keep the copy going.
      </p>
      <div className="flex flex-wrap gap-2">
        <Button
          variant="outline"
          size="sm"
          onClick={() => void api.openPauseSettings().catch(logFailure("opening the switch for pausing apps"))}
        >
          Open settings
        </Button>
        <Button
          variant="ghost"
          size="sm"
          aria-label="Hide the line about pausing"
          onClick={() => void save(SETTINGS.pauseNoticeHidden, true).catch(logFailure("hiding the line about pausing"))}
        >
          Hide
        </Button>
      </div>
    </div>
  );
}
