// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";

async function capabilities(demo: boolean, platform = "windows") {
  vi.resetModules();
  vi.doMock("./demo", () => ({ DEMO: demo }));
  vi.stubEnv("TAURI_ENV_PLATFORM", platform);
  const { CAN } = await import("./platform");
  return CAN;
}

describe("what a build can do", () => {
  afterEach(() => {
    vi.doUnmock("./demo");
    vi.unstubAllEnvs();
  });

  it("is everything in the desktop app", async () => {
    for (const platform of ["windows", "linux"]) {
      expect(Object.values(await capabilities(false, platform)).every(Boolean)).toBe(true);
    }
  });

  it("is nothing that leaves the page in the demo", async () => {
    const can = await capabilities(true);
    expect(Object.keys(can).filter((name) => can[name as keyof typeof can])).toEqual(["trackLive"]);
  });

  it("leaves out the tray, the window, programs, live tracking, updates and files on a phone", async () => {
    const can = await capabilities(false, "android");
    const left = Object.entries(can)
      .filter(([, yes]) => !yes)
      .map(([name]) => name);
    expect(left.sort()).toEqual(
      ["colorWindow", "runInBackground", "sizeWindow", "trackLive", "updateItself", "useFiles", "watchPrograms"].sort(),
    );
  });
});
