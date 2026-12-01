// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Loader2, Settings, Wifi } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { openAppSettings } from "@/lib/tauri";
import { logFailure } from "@/lib/utils";

/**
 * On a phone, says that Android keeps Vaultime from its server at home and
 * lets the player allow it, or open Android's settings once it refused.
 */
export function HomeNetworkNotice({ className }: { className?: string }) {
  const { homeNetwork, allowHomeNetwork } = useCloudSession();
  const [asking, setAsking] = useState(false);
  if (!homeNetwork) return null;

  if (homeNetwork === "refused") {
    return (
      <Notice tone="warning" className={className}>
        Android keeps Vaultime from your server at home. Allow Nearby devices for Vaultime in its settings.
        <Button size="sm" onClick={() => openAppSettings().catch(logFailure("opening Android's settings"))}>
          <Settings className="size-3.5" />
          Open settings
        </Button>
      </Notice>
    );
  }
  return (
    <Notice tone="warning" className={className}>
      Your server is in your home network, which Android lets Vaultime reach once you allow Nearby devices.
      <Button
        size="sm"
        disabled={asking}
        onClick={() => {
          setAsking(true);
          allowHomeNetwork()
            .catch(logFailure("asking for the network at home"))
            .finally(() => setAsking(false));
        }}
      >
        {asking ? <Loader2 className="size-3.5 animate-spin" /> : <Wifi className="size-3.5" />}
        Allow
      </Button>
    </Notice>
  );
}
