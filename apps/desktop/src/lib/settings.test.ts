// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import {
  BACKGROUND_BLUR_PX,
  BACKGROUND_DIM_PERCENT,
  DEFAULT_IDLE_THRESHOLD_SECS,
  DEFAULT_TEXT_SIZE_PERCENT,
  MIN_IDLE_THRESHOLD_SECS,
} from "@/lib/constants";
import { appearanceFromSettings, appearanceSaves, readSetting, SETTINGS, type SaveSetting } from "@/lib/settings";
import { DEFAULT_APPEARANCE, type Appearance } from "@/lib/theme";

/** The stored text `appearanceSaves` writes for each key. */
async function storedAppearance(appearance: Partial<Appearance>): Promise<Record<string, string>> {
  const stored: Record<string, string> = {};
  const save: SaveSetting = async (setting, value) => {
    stored[setting.key] = setting.write(value);
  };
  await Promise.all(appearanceSaves(appearance).map((part) => part.save(save)));
  return stored;
}

describe("SETTINGS", () => {
  it("names each key once", () => {
    const keys = Object.values(SETTINGS).map((setting) => setting.key);
    expect(new Set(keys).size).toBe(keys.length);
  });

  it("reads switches as the core does", () => {
    expect(readSetting({}, SETTINGS.closeToTray)).toBe(true);
    expect(readSetting({ [SETTINGS.closeToTray.key]: "false" }, SETTINGS.closeToTray)).toBe(false);
    expect(readSetting({ [SETTINGS.closeToTray.key]: "off" }, SETTINGS.closeToTray)).toBe(true);
    expect(readSetting({}, SETTINGS.backgroundActive)).toBe(false);
    expect(readSetting({ [SETTINGS.backgroundActive.key]: "true" }, SETTINGS.backgroundActive)).toBe(true);
    expect(readSetting({ [SETTINGS.backgroundActive.key]: "on" }, SETTINGS.backgroundActive)).toBe(true);
    expect(readSetting({ [SETTINGS.backgroundActive.key]: "maybe" }, SETTINGS.backgroundActive)).toBe(false);
  });

  it("reads idle time like tracker", () => {
    const idle = (stored: string) => readSetting({ [SETTINGS.idleThreshold.key]: stored }, SETTINGS.idleThreshold);
    expect(readSetting({}, SETTINGS.idleThreshold)).toBe(DEFAULT_IDLE_THRESHOLD_SECS);
    expect(idle("600")).toBe(600);
    expect(idle("1")).toBe(MIN_IDLE_THRESHOLD_SECS);
    expect(idle("1.5")).toBe(DEFAULT_IDLE_THRESHOLD_SECS);
    expect(idle("-60")).toBe(DEFAULT_IDLE_THRESHOLD_SECS);
    expect(idle("")).toBe(DEFAULT_IDLE_THRESHOLD_SECS);
  });

  it("takes only known choices", () => {
    // Names every object has, like toString, read as unknown.
    const sort = (stored: string) => readSetting({ [SETTINGS.librarySort.key]: stored }, SETTINGS.librarySort);
    expect(sort("played")).toBe("played");
    expect(sort("toString")).toBe("recent");
    expect(readSetting({ [SETTINGS.libraryGroup.key]: "hasOwnProperty" }, SETTINGS.libraryGroup)).toBe("none");
    expect(readSetting({ [SETTINGS.libraryGroup.key]: "launcher" }, SETTINGS.libraryGroup)).toBe("launcher");
  });

  it("knows if cloud backup decided", () => {
    const cloud = (values: Record<string, string>) => readSetting(values, SETTINGS.cloudBackup);
    expect(cloud({})).toBeNull();
    expect(cloud({ [SETTINGS.cloudBackup.key]: "true" })).toBe(true);
    expect(cloud({ [SETTINGS.cloudBackup.key]: "false" })).toBe(false);
    expect(SETTINGS.cloudBackup.write(false)).toBe("false");
  });

  it("reads empty text as none", () => {
    expect(readSetting({ [SETTINGS.cloudServer.key]: "" }, SETTINGS.cloudServer)).toBeNull();
    expect(readSetting({ [SETTINGS.whatsNewSeen.key]: "0.7.1" }, SETTINGS.whatsNewSeen)).toBe("0.7.1");
    expect(SETTINGS.autoBackupFolder.write(null)).toBe("");
  });
});

describe("appearanceFromSettings", () => {
  it("defaults missing and unknown values", () => {
    expect(appearanceFromSettings({})).toEqual(DEFAULT_APPEARANCE);
    expect(
      appearanceFromSettings({
        [SETTINGS.appearanceMode.key]: "sepia",
        [SETTINGS.appearanceGround.key]: "toString",
        [SETTINGS.appearanceAccent.key]: "#12345",
        [SETTINGS.backgroundDim.key]: "much",
      }),
    ).toEqual(DEFAULT_APPEARANCE);
  });

  it("round trips stored values", async () => {
    // Numbers out of range come back within it.
    const appearance = appearanceFromSettings({
      [SETTINGS.appearanceMode.key]: "light",
      [SETTINGS.appearanceGround.key]: "umber",
      [SETTINGS.appearanceAccent.key]: "#AA3355",
      [SETTINGS.backgroundDim.key]: "5",
      [SETTINGS.backgroundBlur.key]: "999",
      [SETTINGS.backgroundSource.key]: "picture",
      [SETTINGS.appearanceGame.key]: "kessler-line",
      [SETTINGS.textSize.key]: "130",
    });
    expect(appearance).toEqual({
      mode: "light",
      ground: "umber",
      accent: "#aa3355",
      source: "picture",
      dim: BACKGROUND_DIM_PERCENT.min,
      blur: BACKGROUND_BLUR_PX.max,
      game: "kessler-line",
      textSize: 130,
    });
    expect(appearanceFromSettings(await storedAppearance(appearance))).toEqual(appearance);
  });

  it("lights pages by recent game", async () => {
    // The game playing or played last lights them until one is picked.
    expect(appearanceFromSettings({ [SETTINGS.appearanceGame.key]: "" }).game).toBeNull();
    expect(await storedAppearance({ game: null })).toEqual({ [SETTINGS.appearanceGame.key]: "" });
  });

  it("takes only offered text sizes", () => {
    const size = (stored: string) => appearanceFromSettings({ [SETTINGS.textSize.key]: stored }).textSize;
    expect(size("150")).toBe(150);
    expect(size("120")).toBe(DEFAULT_TEXT_SIZE_PERCENT);
    expect(size("130.0")).toBe(DEFAULT_TEXT_SIZE_PERCENT);
    expect(size("")).toBe(DEFAULT_TEXT_SIZE_PERCENT);
  });

  it("defaults to game art", () => {
    // The game in front's art shows unless a known other source is set.
    expect(appearanceFromSettings({}).source).toBe("game");
    expect(appearanceFromSettings({ [SETTINGS.backgroundSource.key]: "wallpaper" }).source).toBe("game");
    expect(appearanceFromSettings({ [SETTINGS.backgroundSource.key]: "none" }).source).toBe("none");
  });
});
