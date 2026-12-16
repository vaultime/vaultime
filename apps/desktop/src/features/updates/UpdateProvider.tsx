// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { UPDATE_CHECK_INTERVAL_MS, UPDATE_RESTART_WAIT_MS } from "@/lib/constants";
import { checkForUpdate } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { UpdateStep } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import { UpdateContext, type UpdateStatus } from "./update-context";

/** Looks for new versions at start and every few hours, for the banner and the settings. */
export function UpdateProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<UpdateStatus>("unknown");
  const [version, setVersion] = useState<string | null>(null);
  const [step, setStep] = useState<UpdateStep | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checkedAt, setCheckedAt] = useState<Date | null>(null);
  const [managedBy, setManagedBy] = useState<string | null>(null);
  // Set until the core says whether a package manager brings the updates.
  const busy = useRef(true);
  // The player asked, so a failed check is worth saying.
  const asked = useRef(false);
  // Runs out once an installed version waited too long for its restart.
  const restartWait = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(restartWait.current), []);

  const look = useCallback(() => {
    if (busy.current) return Promise.resolve();
    busy.current = true;
    return checkForUpdate()
      .then((update) => {
        setCheckedAt(new Date());
        setVersion(update?.version ?? null);
        setStatus(update ? "available" : "current");
        setError(null);
        // Each answer holds a handle in the core. Installing asks again.
        void update?.close().catch(() => {});
      })
      .catch((checkError) => {
        // Offline or no update server. A check nobody asked for stays silent.
        if (!asked.current) return;
        setStatus("failed");
        setError(describeError(checkError));
      })
      .finally(() => {
        busy.current = false;
        asked.current = false;
      });
  }, []);

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setInterval> | undefined;
    // Packages of a distribution update through its package manager, never here.
    api
      .updatesManagedBy()
      .catch(() => null)
      .then((manager) => {
        if (cancelled) return;
        if (manager) {
          setManagedBy(manager);
          setStatus("managed");
          return;
        }
        busy.current = false;
        void look();
        timer = setInterval(() => void look(), UPDATE_CHECK_INTERVAL_MS);
      });
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [look]);

  const check = useCallback(async () => {
    if (busy.current) return;
    asked.current = true;
    setStatus("checking");
    await look();
  }, [look]);

  const install = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    setStatus("installing");
    setError(null);
    // A step may come after the answer, which then has the last word.
    let answered = false;
    let restarts = false;
    try {
      // The core asks again. Once it installed, Vaultime restarts, on Windows before any answer.
      const installed = await api.installUpdate((next) => {
        if (!answered) setStep(next);
      });
      if (installed) {
        // Nothing more installs or looks here until the restart, as the old
        // version runs until then and the core refuses a second install.
        restarts = true;
        setVersion(installed);
        // A restart that never comes, as after a quit that could not end,
        // leaves the version in place, which the row then says.
        restartWait.current = window.setTimeout(() => {
          logFailure("restarting into the update")(new Error(`version ${installed} waits for Vaultime to start again`));
          setStatus("installed");
          setStep(null);
        }, UPDATE_RESTART_WAIT_MS);
      } else {
        setVersion(null);
        setStatus("current");
      }
    } catch (installError) {
      setStatus("failed");
      setError(describeError(installError));
    } finally {
      answered = true;
      if (!restarts) {
        busy.current = false;
        setStep(null);
      }
    }
  }, []);

  const value = useMemo(
    () => ({ status, version, step, error, checkedAt, managedBy, check, install }),
    [status, version, step, error, checkedAt, managedBy, check, install],
  );
  return <UpdateContext.Provider value={value}>{children}</UpdateContext.Provider>;
}
