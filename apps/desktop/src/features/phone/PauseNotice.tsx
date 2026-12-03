// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import * as api from "@/lib/tauri";
import { usePageVisible } from "@/lib/use-page-visible";
import { cn, logFailure } from "@/lib/utils";

/**
 * That Android would pause Vaultime once it stays unopened for months, which
 * stops its daily copy of the usage history, with the way to the switch.
 * Shown only while Android would, and asked again each time Vaultime comes
 * back, as from that switch.
 */
export function PauseNotice({ className }: { className?: string }) {
  const visible = usePageVisible();
  const [pauses, setPauses] = useState(false);

  useEffect(() => {
    if (!visible) return;
    let cancelled = false;
    api.pausesWhenUnused().then(
      (answer) => !cancelled && setPauses(answer === true),
      logFailure("checking whether Android pauses Vaultime"),
    );
    return () => {
      cancelled = true;
    };
  }, [visible]);

  if (!pauses) return null;
  return (
    <div className={cn("flex flex-wrap items-center gap-x-4 gap-y-2 text-ui text-soft", className)}>
      <p className="min-w-0 flex-1 basis-60">
        Android pauses apps left unopened for a few months. That stops Vaultime&apos;s daily copy of the usage history,
        which Android keeps only about ten days. Turn off pausing for Vaultime to keep the copy going.
      </p>
      <Button
        variant="outline"
        size="sm"
        onClick={() => void api.openPauseSettings().catch(logFailure("opening the switch for pausing apps"))}
      >
        Open settings
      </Button>
    </div>
  );
}
