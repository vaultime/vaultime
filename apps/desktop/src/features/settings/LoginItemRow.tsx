// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useState } from "react";
import { ErrorLine } from "@/components/layout/ErrorLine";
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
  readError = null,
  label,
  hint,
  onError,
}: {
  /** The login item's state, null when it could not be read. */
  initial: LoginItem | null;
  /** Why it could not be read. */
  readError?: string | null;
  label: string;
  /** What starting at login does, under the switch. */
  hint: string;
  /** Says what failed in the row's section, and null takes that back as a change starts. */
  onError: (message: string | null) => void;
}) {
  const [state, setState] = useState(initial);
  const [unread, setUnread] = useState(initial === null ? readError : null);
  const failed = useEffectEvent(onError);

  // Back from System Settings, the window takes the focus again.
  useEffect(() => {
    if (state !== "blocked") return;
    function again() {
      loginItem()
        .then(setState)
        .catch((readAgainError) => failed(`Vaultime could not read the login item again: ${describeError(readAgainError)}`));
    }
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, [state]);

  async function change(on: boolean) {
    setState(on ? "on" : "off");
    onError(null);
    try {
      await (on ? enableAutostart() : disableAutostart());
    } catch (changeError) {
      setState(on ? "off" : "on");
      onError(describeError(changeError));
      return;
    }
    // macOS keeps a login item the player turned off in System Settings from starting.
    try {
      setState(await loginItem());
    } catch (readBackError) {
      onError(`Vaultime turned it ${on ? "on" : "off"} but could not read it back: ${describeError(readBackError)}`);
    }
  }

  async function readAgain() {
    try {
      setState(await loginItem());
      setUnread(null);
    } catch (againError) {
      setUnread(describeError(againError));
    }
  }

  if (state === null) {
    return (
      <PageRow
        label={label}
        hint={<ErrorLine as="span">Vaultime could not read whether it starts when you log in: {unread}</ErrorLine>}
      >
        <Button variant="outline" size="sm" onClick={() => void readAgain()}>
          Try again
        </Button>
      </PageRow>
    );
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
