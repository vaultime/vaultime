// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { createContext, useContext } from "react";
import type { UpdateStep } from "@/lib/types";

export type UpdateStatus = "unknown" | "checking" | "current" | "available" | "installing" | "failed" | "managed";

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

export function useUpdates(): UpdateState {
  const value = useContext(UpdateContext);
  if (!value) throw new Error("useUpdates needs an UpdateProvider");
  return value;
}
