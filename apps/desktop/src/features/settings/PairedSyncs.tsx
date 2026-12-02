// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { PHONE_PAIRED_SYNC_MS } from "@/lib/constants";
import { pairingSyncAll } from "@/lib/tauri";
import { usePageVisible } from "@/lib/use-page-visible";
import { logFailure } from "@/lib/utils";

/**
 * On a phone, syncs with the computers it paired with while Vaultime is in
 * front: at once each time it comes back and every PHONE_PAIRED_SYNC_MS, as
 * Android stops the page behind other apps. A desktop syncs in the core.
 */
export function PairedSyncs() {
  const visible = usePageVisible();
  useEffect(() => {
    if (!visible) return;
    const sync = () => void pairingSyncAll().catch(logFailure("syncing with the paired computers"));
    const first = window.setTimeout(sync, 0);
    const timer = window.setInterval(sync, PHONE_PAIRED_SYNC_MS);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [visible]);
  return null;
}
