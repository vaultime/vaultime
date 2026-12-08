// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Loader2, Settings, Wifi } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useCloudSession } from "@/features/cloud/cloud-context";
import type { HomeNetwork } from "@/features/cloud/cloud-store";
import { openAppSettings } from "@/lib/tauri";
import { describeError } from "@/lib/utils";

/**
 * On a phone, says that Android keeps Vaultime from `what` in the network
 * at home and lets the player allow it, or open Android's settings once
 * they refused, as Android asks no more then.
 */
export function NearbyNotice({
  state,
  what,
  onAllow,
  className,
}: {
  state: HomeNetwork;
  /** What Vaultime cannot reach, like "your server at home". */
  what: string;
  onAllow: () => Promise<void>;
  className?: string;
}) {
  const [asking, setAsking] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const failed = (doing: string) => (error: unknown) => setFailure(`${doing} failed: ${describeError(error)}`);

  return (
    <Notice tone="warning" className={className}>
      {state === "refused"
        ? `Android keeps Vaultime from ${what}. Allow Nearby devices for Vaultime in its settings.`
        : `Allow Nearby devices so Vaultime reaches ${what}.`}
      {failure && ` ${failure}`}
      {state === "refused" ? (
        <Button
          size="sm"
          onClick={() => {
            setFailure(null);
            openAppSettings().catch(failed("Opening Android's settings"));
          }}
        >
          <Settings className="size-3.5" />
          Open settings
        </Button>
      ) : (
        <Button
          size="sm"
          disabled={asking}
          onClick={() => {
            setAsking(true);
            setFailure(null);
            onAllow()
              .catch(failed("Asking Android"))
              .finally(() => setAsking(false));
          }}
        >
          {asking ? <Loader2 className="size-3.5 animate-spin" /> : <Wifi className="size-3.5" />}
          Allow
        </Button>
      )}
    </Notice>
  );
}

/** The notice for the server at home of the cloud account. */
export function HomeNetworkNotice({ className }: { className?: string }) {
  const { homeNetwork, allowHomeNetwork } = useCloudSession();
  if (!homeNetwork) return null;
  return <NearbyNotice state={homeNetwork} what="your server at home" onAllow={allowHomeNetwork} className={className} />;
}
