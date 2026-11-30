// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { readSetting, type SettingSpec } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { Setting } from "@/lib/types";
import { SettingsContext } from "./settings-context";

function byKey(settings: Setting[]): Record<string, string> {
  return Object.fromEntries(settings.map((setting) => [setting.key, setting.value]));
}

/**
 * The stored settings, read for the whole app at start and after a restore,
 * and kept as they are saved. The app draws once they are read, so no page
 * changes a setting after its first frame. The look of the last run is on
 * the page already.
 */
export function SettingsProvider({ children }: { children: ReactNode }) {
  const [values, setValues] = useState<Record<string, string> | null>(null);
  const [read, setRead] = useState(false);

  useEffect(() => {
    let cancelled = false;
    api
      .listSettings()
      .then((settings) => {
        if (cancelled) return;
        setValues(byKey(settings));
        setRead(true);
      })
      .catch(() => {
        // The app works with the defaults when the settings cannot be read.
        if (!cancelled) setValues({});
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const save = useCallback(async <T,>(setting: SettingSpec<T>, value: T) => {
    const stored = setting.write(value);
    await api.setSetting(setting.key, stored);
    setValues((current) => ({ ...current, [setting.key]: stored }));
  }, []);

  const [reloads, setReloads] = useState(0);
  const reload = useCallback(async () => {
    setValues(byKey(await api.listSettings()));
    setRead(true);
    setReloads((count) => count + 1);
  }, []);

  const state = useMemo(
    () =>
      values
        ? { values, read, get: <T,>(setting: SettingSpec<T>) => readSetting(values, setting), save, reload, reloads }
        : null,
    [values, read, save, reload, reloads],
  );
  if (!state) return null;
  return <SettingsContext.Provider value={state}>{children}</SettingsContext.Provider>;
}
