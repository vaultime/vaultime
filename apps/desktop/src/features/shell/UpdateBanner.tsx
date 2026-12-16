// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { useLocation } from "react-router";
import { Download, Loader2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { RESTART_BY_HAND, useFocusOnceInstalled, useUpdates } from "@/features/updates/update-context";
import { focusPage } from "@/lib/anchors";

export function UpdateBanner() {
  const { status, version, error, install } = useUpdates();
  // A newer version than the one dismissed shows the banner again.
  const [dismissed, setDismissed] = useState<string | null>(null);
  // The Updates row on Settings says the same, so there the banner only shows it.
  const speaks = useLocation().pathname !== "/settings";
  useFocusOnceInstalled(status);

  if (!version || dismissed === version) {
    return null;
  }

  const installing = status === "installing";
  const installed = status === "installed";
  const failed = status === "failed" && error;
  const name = <span className="font-semibold">v{version}</span>;
  return (
    <div className="flex items-center justify-between gap-4 border-b border-accent/30 bg-accent/10 px-(--gutter) py-2.5">
      <p className="text-sm text-text">
        {!installed && <>Vaultime {name} is available.</>}
        {/* Both regions are there before they fill, as words that come with their region may go unheard.
            Keyed, as a node that turns into a region may not be heard either. */}
        <span key={speaks ? "status" : "quiet-status"} role={speaks ? "status" : undefined}>
          {installed && (
            <>
              Vaultime {name} is installed. {RESTART_BY_HAND}
            </>
          )}
        </span>
        <span key={speaks ? "alert" : "quiet-alert"} role={speaks ? "alert" : undefined} className="text-amber">
          {failed && <span className="ml-2">The update failed: {error}</span>}
        </span>
      </p>
      <div className="flex items-center gap-2">
        {/* Busy, it keeps the focus, which a disabled button would drop. */}
        {!installed && (
          <Button size="sm" onClick={() => void install()} disabled={installing} focusableWhenDisabled>
            {installing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Download className="h-3.5 w-3.5" />}
            {installing ? "Installing" : "Update and restart"}
          </Button>
        )}
        <button
          type="button"
          onClick={() => {
            focusPage();
            setDismissed(version);
          }}
          aria-label="Dismiss"
          className="rounded-full p-1.5 text-faint hover:bg-glint/10 hover:text-text"
        >
          <X className="h-4 w-4" />
        </button>
      </div>
    </div>
  );
}
