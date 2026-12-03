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
    // The next file would otherwise import the copy built for this platform.
    vi.resetModules();
  });

  it("is everything in the desktop app", async () => {
    for (const platform of ["windows", "linux", "darwin"]) {
      expect(Object.values(await capabilities(false, platform)).every(Boolean)).toBe(true);
    }
  });

  it("is nothing that leaves the page in the demo", async () => {
    const can = await capabilities(true);
    expect(Object.keys(can).filter((name) => can[name as keyof typeof can]).sort()).toEqual(["readSteam", "shareImages", "trackLive"]);
  });

  it("leaves out the tray, window sizes, programs, Steam, live tracking, updates, files and sharing on a phone", async () => {
    const can = await capabilities(false, "android");
    const left = Object.entries(can)
      .filter(([, yes]) => !yes)
      .map(([name]) => name);
    expect(left.sort()).toEqual(
      [
        "readSteam",
        "runInBackground",
        "shareImages",
        "sizeWindow",
        "trackLive",
        "updateItself",
        "useFiles",
        "watchPrograms",
      ].sort(),
    );
  });
});

describe("the label of a shortcut", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.resetModules();
  });

  it("names Command on a Mac and Ctrl elsewhere", async () => {
    for (const [platform, label] of [
      ["darwin", "⌘K"],
      ["windows", "Ctrl K"],
      ["linux", "Ctrl K"],
    ]) {
      vi.resetModules();
      vi.stubEnv("TAURI_ENV_PLATFORM", platform);
      expect((await import("./platform")).shortcutLabel("K")).toBe(label);
    }
  });
});

// Lines that mean a PC on every device: the PC a session slept on, a PC
// with a Steam account and the log.
const A_PC_ANYWHERE = ["the PC slept", "another PC with your Steam account", "logFailure("];
const COMMENT = /^\s*(\/\/|\*|\/\*|\{\/\*)/;

describe("the word for a device that keeps playtime", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.resetModules();
  });

  it("is PC on Windows and Linux, Mac on macOS and device on Android", async () => {
    for (const [platform, word] of [
      ["windows", "PC"],
      ["linux", "PC"],
      ["darwin", "Mac"],
      ["android", "device"],
    ]) {
      vi.resetModules();
      vi.stubEnv("TAURI_ENV_PLATFORM", platform);
      expect((await import("./platform")).DEVICE).toBe(word);
    }
  });

  it("stays PC for other devices beside a Mac", async () => {
    for (const [platform, word] of [
      ["windows", "PC"],
      ["darwin", "PC"],
      ["android", "device"],
    ]) {
      vi.resetModules();
      vi.stubEnv("TAURI_ENV_PLATFORM", platform);
      expect((await import("./platform")).ANY_DEVICE).toBe(word);
    }
  });

  it("is what the pages say, never PC itself", () => {
    const sources = import.meta.glob<string>(["../**/*.{ts,tsx}", "!../**/*.test.*", "!../dev/**", "!./platform.ts"], {
      query: "?raw",
      import: "default",
      eager: true,
    });
    const said = Object.entries(sources).flatMap(([file, text]) =>
      text
        .split("\n")
        .filter((line) => /\bPCs?\b/.test(line) && !COMMENT.test(line))
        .filter((line) => !A_PC_ANYWHERE.some((marker) => line.includes(marker)))
        .map((line) => `${file}: ${line.trim()}`),
    );
    expect(Object.keys(sources).length).toBeGreaterThan(100);
    expect(said).toEqual([]);
  });
});
