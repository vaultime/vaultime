// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { createContext, useContext } from "react";
import type { SaveSetting, SettingSpec } from "@/lib/settings";

export interface SettingsState {
  /** The stored text of the settings by key, as read last and saved since. */
  values: Record<string, string>;
  /** False when reading them failed and the defaults stand in. */
  read: boolean;
  /** The value of a setting, see `SETTINGS`. */
  get: <T>(setting: SettingSpec<T>) => T;
  /** Saves a setting and keeps its value for everything that reads it. */
  save: SaveSetting;
  /** Reads the settings again, after a restore replaced those that are not kept per PC. */
  reload: () => Promise<void>;
  /** How many times `reload` read them, so state taken from them once can follow a restore. */
  reloads: number;
}

/** Why a save is refused while the settings could not be read. */
export const SETTINGS_UNREAD = "Vaultime could not read your settings, so it saves none until it can read them.";

export const SettingsContext = createContext<SettingsState | null>(null);

export function useSettings(): SettingsState {
  const value = useContext(SettingsContext);
  if (!value) throw new Error("useSettings needs a SettingsProvider");
  return value;
}
