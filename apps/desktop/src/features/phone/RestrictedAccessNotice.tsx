// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import * as api from "@/lib/tauri";
import { logFailure } from "@/lib/utils";

/**
 * The way past Android 15 and later, which deny usage access to an app
 * installed from a file or keep its switch grey until the player allows
 * restricted settings in App info. Shown once the player went to give it.
 */
export function RestrictedAccessNotice({ className }: { className?: string }) {
  return (
    <Notice className={className}>
      <p>
        Did Android deny the access or keep the switch grey? It holds usage access back for apps installed from a
        file. In App info, tap the menu in its corner, choose Allow restricted settings and try again.
      </p>
      <Button
        variant="outline"
        size="sm"
        className="mt-3"
        onClick={() => void api.openAppInfo().catch(logFailure("opening App info"))}
      >
        Open App info
      </Button>
    </Notice>
  );
}
