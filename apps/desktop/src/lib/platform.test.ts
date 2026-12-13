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

  it("stays inside page in demo", async () => {
    // The demo takes none of the keys of the browser's tabs.
    const can = await capabilities(true);
    expect(Object.keys(can).filter((name) => can[name as keyof typeof can]).sort()).toEqual(["readSteam", "shareImages", "trackLive"]);
  });

  it("leaves desktop parts off phone", async () => {
    // A phone has no tray, window sizes, programs, Steam, live tracking, updates or folders.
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

  it("desktop writes where player picked", async () => {
    const { saveFile, core } = await files("windows", "C:\\Exports\\sessions.csv");
    const write = vi.fn(async () => {});
    expect(await saveFile(options, write)).toBe("C:\\Exports\\sessions.csv");
    expect(write).toHaveBeenCalledWith("C:\\Exports\\sessions.csv");
    expect(await saveFile(options, async () => "C:\\Exports\\sessions.csv.txt")).toBe("C:\\Exports\\sessions.csv.txt");
    expect(core.stageDocument).not.toHaveBeenCalled();
  });

  it("phone copies cache into document", async () => {
    // The phone writes into its cache first.
    const { saveFile, core } = await files("android", "content://downloads/7");
    const write = vi.fn(async () => {});
    expect(await saveFile(options, write)).toBe("My sessions.csv");
    expect(write).toHaveBeenCalledWith("/cache/documents/1/sessions.csv");
    expect(core.saveDocument).toHaveBeenCalledWith("content://downloads/7", "/cache/documents/1/sessions.csv");
    expect(core.discardDocument).not.toHaveBeenCalled();
    expect(core.removeUnsavedDocument).not.toHaveBeenCalled();
  });

  it("clears up after failed write", async () => {
    // Both the staged file and the empty document go.
    const { saveFile, core } = await files("android", "content://downloads/7");
    await expect(saveFile(options, async () => Promise.reject(new Error("disk full")))).rejects.toThrow("disk full");
    expect(core.saveDocument).not.toHaveBeenCalled();
    expect(core.discardDocument).toHaveBeenCalledWith("/cache/documents/1/sessions.csv");
    expect(core.removeUnsavedDocument).toHaveBeenCalledWith("content://downloads/7");
  });

  it("leaves no empty document", async () => {
    // Staging or the copy into the document fails.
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

  it("phone opens cached copy", async () => {
    // The copy in the cache goes once it was read.
    const { openFile, dialog, core } = await files("android", "content://downloads/9");
    const opened = await openFile({ filters: [{ name: "Backup", extensions: ["zip"] }] });
    expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({ multiple: false, directory: false }));
    expect(opened).toMatchObject({ path: "/cache/documents/2/document", name: "backup.zip" });
    // Copied as it is, as large as a backup may be.
    expect(core.openDocument).toHaveBeenCalledWith("content://downloads/9", false);
    await opened?.release();
    expect(core.discardDocument).toHaveBeenCalledWith("/cache/documents/2/document");
  });

  it("desktop opens file in place", async () => {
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

  it("names Command or Ctrl", async () => {
    // A Mac shows Command, Windows and Linux show Ctrl.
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

// Lines that mean a PC on every device: a PC with a Steam account and the log.
const A_PC_ANYWHERE = ["another PC with your Steam account", "logFailure("];
const COMMENT = /^\s*(\/\/|\*|\/\*|\{\/\*)/;

describe("the word for a device that keeps playtime", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.resetModules();
  });

  it("follows the platform", async () => {
    // Windows and Linux say PC, macOS says Mac and Android says device.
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

  it("stays PC beside a Mac", async () => {
    // A Mac names the other devices PCs.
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

  it("is what pages say", () => {
    // No page names a PC itself.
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
