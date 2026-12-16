// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { createContext, useContext, useLayoutEffect } from "react";
import { focusPage } from "@/lib/anchors";
import type { UpdateStep } from "@/lib/types";

/**
 * Where updates stand. `installed`: the version is in place, but the restart
 * into it did not come, so it runs once Vaultime starts again.
 */
export type UpdateStatus =
  | "unknown"
  | "checking"
  | "current"
  | "available"
  | "installing"
  | "installed"
  | "failed"
  | "managed";

export interface UpdateState {
  status: UpdateStatus;
  /** The version ready to install, while one is. */
  version: string | null;
  /** How the install goes while one runs: the download, with its share where the server names the size, or the install. */
  step: UpdateStep | null;
  /** Why the last check or install failed. */
  error: string | null;
  /** When the update server last answered. */
  checkedAt: Date | null;
  /** What brings the updates when a distribution package installed Vaultime, like "the AUR". */
  managedBy: string | null;
  /** Looks for a new version now. */
  check: () => Promise<void>;
  /** Downloads the new version, installs it and restarts, quitting first as every quit does. */
  install: () => Promise<void>;
}

export const UpdateContext = createContext<UpdateState | null>(null);

/** What the player does once the restart into an installed version did not come. */
export const RESTART_BY_HAND = "Quit Vaultime and open it again to run it.";

/**
 * Gives the page the focus when an installed version took away the install
 * button that had it, as nothing is left to do there.
 */
export function useFocusOnceInstalled(status: UpdateStatus) {
  useLayoutEffect(() => {
    if (status === "installed" && document.activeElement === document.body) focusPage();
  }, [status]);
}

export function useUpdates(): UpdateState {
  const value = useContext(UpdateContext);
  if (!value) throw new Error("useUpdates needs an UpdateProvider");
  return value;
}
