// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { readSetting, type SettingSpec } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { Setting } from "@/lib/types";
import { SETTINGS_UNREAD, SettingsContext } from "./settings-context";

function byKey(settings: Setting[]): Record<string, string> {
  return Object.fromEntries(settings.map((setting) => [setting.key, setting.value]));
}

/**
 * The stored settings, read for the whole app at start and after a restore,
 * and kept as they are saved. The app draws once they are read, so no page
 * changes a setting after its first frame. The look of the last run is on
 * the page already. Settings that could not be read leave the defaults to
 * the pages and take no save until a read succeeds, so nothing writes over
 * them.
 */
export function SettingsProvider({ children }: { children: ReactNode }) {
  const [values, setValues] = useState<Record<string, string> | null>(null);
  const [read, setRead] = useState(false);
  // `read` for `save`, which keeps its identity for the stores that hold it.
  const readRef = useRef(false);
  const noteRead = useCallback(() => {
    readRef.current = true;
    setRead(true);
  }, []);

  useEffect(() => {
    let cancelled = false;
    api
      .listSettings()
      .then((settings) => {
        if (cancelled) return;
        setValues(byKey(settings));
        noteRead();
      })
      .catch(() => {
        // The app works with the defaults when the settings cannot be read.
        if (!cancelled) setValues({});
      });
    return () => {
      cancelled = true;
    };
  }, [noteRead]);

  const save = useCallback(async <T,>(setting: SettingSpec<T>, value: T) => {
    if (!readRef.current) throw new Error(SETTINGS_UNREAD);
    const stored = setting.write(value);
    await api.setSetting(setting.key, stored);
    setValues((current) => ({ ...current, [setting.key]: stored }));
  }, []);

  const [reloads, setReloads] = useState(0);
  const reload = useCallback(async () => {
    setValues(byKey(await api.listSettings()));
    noteRead();
    setReloads((count) => count + 1);
  }, [noteRead]);

  const state = useMemo(
    () =>
      values
        ? { values, read, get: <T,>(setting: SettingSpec<T>) => readSetting(values, setting), save, reload, reloads }
        : null,
    [values, read, save, reload, reloads],
  );
  if (values === null) return null;
  return <SettingsContext.Provider value={state}>{children}</SettingsContext.Provider>;
}
