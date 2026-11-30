// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { SettingsState } from "@/features/settings/settings-context";
import { readSetting } from "@/lib/settings";

/** A settings context over the stored `values`. `store` gets each save as the key and its stored text. */
export function fakeSettings(
  values: Record<string, string> = {},
  {
    store = async () => {},
    ...rest
  }: Partial<Pick<SettingsState, "read" | "reload" | "reloads">> & {
    store?: (key: string, value: string) => Promise<void>;
  } = {},
): SettingsState {
  return {
    values,
    read: true,
    get: (setting) => readSetting(values, setting),
    save: (setting, value) => store(setting.key, setting.write(value)),
    reload: async () => {},
    reloads: 0,
    ...rest,
  };
}
