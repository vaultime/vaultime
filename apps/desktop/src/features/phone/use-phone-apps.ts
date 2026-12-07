// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/tauri";
import type { PhoneApp } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { readUsageHistory } from "./usage-read";

/**
 * The apps of the phone to pick games from while `active`, with the picks.
 * Apps that call themselves games show first, every app on request.
 */
export function usePhoneApps(active: boolean) {
  const [apps, setApps] = useState<PhoneApp[] | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [everyApp, setEveryApp] = useState(false);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    api
      .listPhoneApps()
      .then((found) => {
        if (cancelled) return;
        setError(null);
        setApps(found);
        // Games not in the library yet start picked.
        setPicked(new Set(found.filter((app) => app.game && !app.in_library).map((app) => app.package)));
        // A phone without any app that calls itself a game shows them all,
        // and a tick given while the list loaded stays.
        setEveryApp((shown) => shown || !found.some((app) => app.game));
      })
      .catch((listError) => {
        if (!cancelled) setError(describeError(listError));
      });
    return () => {
      cancelled = true;
    };
  }, [active]);

  const toggle = useCallback((pkg: string) => {
    setPicked((now) => {
      const next = new Set(now);
      if (!next.delete(pkg)) next.add(pkg);
      return next;
    });
  }, []);

  /** Adds the picked apps the list shows as games and reads their recent play. True once they are in. */
  const add = useCallback(async (): Promise<boolean> => {
    const chosen = chosenOf(apps, picked, everyApp);
    if (chosen.length === 0) return true;
    setAdding(true);
    setError(null);
    try {
      await api.addPhoneGames(chosen.map(({ package: pkg, label }) => ({ package: pkg, label })));
      // As every read does, so what it held back shows and is read again.
      // The caller loads the library once the games are in.
      await readUsageHistory(() => Promise.resolve());
      return true;
    } catch (addError) {
      setError(describeError(addError));
      return false;
    } finally {
      setAdding(false);
    }
  }, [apps, picked, everyApp]);

  const shown = (apps ?? []).filter((app) => shows(app, everyApp));
  const pickedCount = chosenOf(apps, picked, everyApp).length;
  return { apps, shown, picked, toggle, everyApp, setEveryApp, add, adding, pickedCount, error };
}

function shows(app: PhoneApp, everyApp: boolean): boolean {
  return everyApp || app.game || app.in_library;
}

/** The picks to add, which leaves out apps the list hides once "Show every app" is off. */
function chosenOf(apps: PhoneApp[] | null, picked: Set<string>, everyApp: boolean): PhoneApp[] {
  return (apps ?? []).filter((app) => shows(app, everyApp) && picked.has(app.package) && !app.in_library);
}
