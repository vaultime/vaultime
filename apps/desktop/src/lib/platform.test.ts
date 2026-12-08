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

  it("is nothing that leaves the page or takes the keys of the browser's tabs in the demo", async () => {
    const can = await capabilities(true);
    expect(Object.keys(can).filter((name) => can[name as keyof typeof can]).sort()).toEqual(["readSteam", "shareImages", "trackLive"]);
  });

  it("leaves out the tray, window sizes, programs, Steam, live tracking, updates and folders on a phone", async () => {
    const can = await capabilities(false, "android");
    const left = Object.entries(can)
      .filter(([, yes]) => !yes)
      .map(([name]) => name);
    expect(left.sort()).toEqual(
      [
        "readSteam",
        "runInBackground",
        "sizeWindow",
        "trackLive",
        "updateItself",
        "useFiles",
        "watchPrograms",
      ].sort(),
    );
  });
});

describe("files saved and opened through the system's picker", () => {
  async function files(platform: string, picked: string | null) {
    vi.resetModules();
    vi.stubEnv("TAURI_ENV_PLATFORM", platform);
    const dialog = { save: vi.fn(async () => picked), open: vi.fn(async () => picked) };
    const core = {
      stageDocument: vi.fn(async (name: string) => `/cache/documents/1/${name}`),
      saveDocument: vi.fn(async () => "My sessions.csv"),
      openDocument: vi.fn(async () => ({ path: "/cache/documents/2/document", name: "backup.zip" })),
      discardDocument: vi.fn(async () => {}),
      removeUnsavedDocument: vi.fn(async () => {}),
    };
    vi.doMock("@tauri-apps/plugin-dialog", () => dialog);
    vi.doMock("./tauri", () => core);
    return { ...(await import("./platform")), dialog, core };
  }
  const options = { defaultPath: "sessions.csv" };

  it("opens zips under both spellings", async () => {
    const [desktop] = (await files("linux", null)).BACKUP_FILES_TO_OPEN;
    expect(desktop.extensions).toEqual(["zip", "ZIP"]);
    const [phone] = (await files("android", null)).BACKUP_FILES_TO_OPEN;
    expect(phone.extensions).toContain("application/x-zip-compressed");
  });

  afterEach(() => {
    vi.doUnmock("@tauri-apps/plugin-dialog");
    vi.doUnmock("./tauri");
    vi.unstubAllEnvs();
    vi.resetModules();
  });

  it("writes where the player picked on a desktop", async () => {
    const { saveFile, core } = await files("windows", "C:\\Exports\\sessions.csv");
    const write = vi.fn(async () => {});
    expect(await saveFile(options, write)).toBe("C:\\Exports\\sessions.csv");
    expect(write).toHaveBeenCalledWith("C:\\Exports\\sessions.csv");
    expect(await saveFile(options, async () => "C:\\Exports\\sessions.csv.txt")).toBe("C:\\Exports\\sessions.csv.txt");
    expect(core.stageDocument).not.toHaveBeenCalled();
  });

  it("writes into the cache on a phone and copies that into the picked document", async () => {
    const { saveFile, core } = await files("android", "content://downloads/7");
    const write = vi.fn(async () => {});
    expect(await saveFile(options, write)).toBe("My sessions.csv");
    expect(write).toHaveBeenCalledWith("/cache/documents/1/sessions.csv");
    expect(core.saveDocument).toHaveBeenCalledWith("content://downloads/7", "/cache/documents/1/sessions.csv");
    expect(core.discardDocument).not.toHaveBeenCalled();
    expect(core.removeUnsavedDocument).not.toHaveBeenCalled();
  });

  it("clears the staged file and the empty document when the core could not write it", async () => {
    const { saveFile, core } = await files("android", "content://downloads/7");
    await expect(saveFile(options, async () => Promise.reject(new Error("disk full")))).rejects.toThrow("disk full");
    expect(core.saveDocument).not.toHaveBeenCalled();
    expect(core.discardDocument).toHaveBeenCalledWith("/cache/documents/1/sessions.csv");
    expect(core.removeUnsavedDocument).toHaveBeenCalledWith("content://downloads/7");
  });

  it("leaves no empty document when staging or the copy fails", async () => {
    const { saveFile, core } = await files("android", "content://downloads/7");
    core.saveDocument.mockRejectedValueOnce(new Error("the provider went offline"));
    await expect(saveFile(options, async () => {})).rejects.toThrow("the provider went offline");
    expect(core.removeUnsavedDocument).toHaveBeenCalledWith("content://downloads/7");

    core.removeUnsavedDocument.mockClear();
    core.stageDocument.mockRejectedValueOnce(new Error("no cache folder"));
    const write = vi.fn(async () => {});
    await expect(saveFile(options, write)).rejects.toThrow("no cache folder");
    expect(write).not.toHaveBeenCalled();
    expect(core.removeUnsavedDocument).toHaveBeenCalledWith("content://downloads/7");
  });

  it("writes nothing when the player cancels", async () => {
    const { saveFile, openFile, core } = await files("android", null);
    const write = vi.fn(async () => {});
    expect(await saveFile(options, write)).toBeNull();
    expect(await openFile({})).toBeNull();
    expect(write).not.toHaveBeenCalled();
    expect(core.stageDocument).not.toHaveBeenCalled();
    expect(core.openDocument).not.toHaveBeenCalled();
  });

  it("opens a copy in the cache on a phone and lets it go once read", async () => {
    const { openFile, dialog, core } = await files("android", "content://downloads/9");
    const opened = await openFile({ filters: [{ name: "Backup", extensions: ["zip"] }] });
    expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({ multiple: false, directory: false }));
    expect(opened).toMatchObject({ path: "/cache/documents/2/document", name: "backup.zip" });
    // Copied as it is, as large as a backup may be.
    expect(core.openDocument).toHaveBeenCalledWith("content://downloads/9", false);
    await opened?.release();
    expect(core.discardDocument).toHaveBeenCalledWith("/cache/documents/2/document");
  });

  it("opens the picked file where it is on a desktop", async () => {
    const { openFile, core } = await files("linux", "/home/anna/backup.zip");
    expect(await openFile({})).toMatchObject({ path: "/home/anna/backup.zip", name: "/home/anna/backup.zip" });
    expect(core.openDocument).not.toHaveBeenCalled();
  });

  /** The extensions the picker offered for a picture, in lower case. */
  function offered(dialog: { open: { mock: { calls: unknown[][] } } }): string[] {
    const [[{ filters }]] = dialog.open.mock.calls as [[{ filters: { extensions: string[] }[] }]];
    return filters.flatMap((filter) => filter.extensions.map((extension) => extension.toLowerCase()));
  }

  it("offers phones camera photos", async () => {
    const { openPicture, dialog, core } = await files("android", "content://media/external/images/41");
    const opened = await openPicture({ title: "Choose a cover image", typeName: "Images" });
    expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({ title: "Choose a cover image", multiple: false }));
    expect(offered(dialog)).toEqual(expect.arrayContaining(["png", "jpg", "webp", "svg", "heic", "heif", "avif"]));
    // Never every image, as Android would then offer types the core cannot read and Android does not turn into PNG.
    expect(offered(dialog)).not.toContain("image/*");
    expect(core.openDocument).toHaveBeenCalledWith("content://media/external/images/41", true);
    expect(opened).toMatchObject({ path: "/cache/documents/2/document" });
  });

  it("offers desktops readable pictures", async () => {
    for (const platform of ["windows", "linux", "darwin"]) {
      const { openPicture, dialog, core } = await files(platform, "/home/anna/cover.png");
      expect(await openPicture({ title: "Choose a background picture", typeName: "Pictures" })).toMatchObject({
        path: "/home/anna/cover.png",
      });
      expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({ filters: [expect.objectContaining({ name: "Pictures" })] }));
      expect(offered(dialog)).toEqual(expect.arrayContaining(["png", "jpg", "webp", "svg"]));
      for (const photo of ["heic", "heif", "avif"]) expect(offered(dialog), platform).not.toContain(photo);
      expect(core.openDocument).not.toHaveBeenCalled();
    }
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
