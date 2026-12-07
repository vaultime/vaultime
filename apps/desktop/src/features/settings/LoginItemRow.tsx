// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { PageRow } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { disableAutostart, enableAutostart, loginItem, openLoginItems } from "@/lib/platform";
import type { LoginItem } from "@/lib/types";
import { describeError } from "@/lib/utils";

/** Why a copy macOS moved to start it cannot start at login, and what helps. */
const MOVED_HINT =
  "macOS opened this copy from a place it clears when your Mac restarts, so it cannot start when you log in. Move Vaultime to Applications and open it from there.";

/**
 * The switch that starts Vaultime when the player logs in, as the system's
 * own settings have it. Where the player turned Vaultime off in System
 * Settings of a Mac, only they can turn it on there, so the row leads there.
 * A copy macOS moved to start it says to move Vaultime first.
 */
export function LoginItemRow({
  initial,
  label,
  hint,
  onError,
}: {
  initial: LoginItem;
  label: string;
  /** What starting at login does, under the switch. */
  hint: string;
  onError: (message: string) => void;
}) {
  const [state, setState] = useState(initial);

  // Back from System Settings, the window takes the focus again.
  useEffect(() => {
    if (state !== "blocked") return;
    function again() {
      loginItem()
        .then(setState)
        .catch(() => {});
    }
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, [state]);

  async function change(on: boolean) {
    setState(on ? "on" : "off");
    try {
      await (on ? enableAutostart() : disableAutostart());
    } catch (changeError) {
      setState(on ? "off" : "on");
      onError(describeError(changeError));
      return;
    }
    // macOS keeps a login item the player turned off in System Settings from starting.
    setState(await loginItem().catch((): LoginItem => (on ? "on" : "off")));
  }

  if (state === "blocked") {
    return (
      <PageRow
        label={label}
        hint="macOS keeps Vaultime from starting when you log in. Allow it in System Settings, General, Login Items."
      >
        <Button variant="outline" size="sm" onClick={() => openLoginItems().catch((openError) => onError(describeError(openError)))}>
          Open Login Items
        </Button>
      </PageRow>
    );
  }
  const moved = state === "moved";
  return (
    <PageRow label={label} htmlFor="autostart" hint={moved ? MOVED_HINT : hint}>
      <Switch
        id="autostart"
        checked={state === "on"}
        disabled={moved}
        onCheckedChange={(checked) => void change(checked)}
      />
    </PageRow>
  );
}
