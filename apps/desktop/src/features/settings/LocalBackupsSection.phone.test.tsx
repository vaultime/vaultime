// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import type { CAN as Can, OpenedFile } from "@/lib/platform";
import type { LocalBackupSummary } from "@/lib/types";
import { LocalBackupsSection } from "./LocalBackupsSection";
import { fakeSettings } from "@/test/settings";

const STAGED = "/data/cache/documents/1/vaultime-backup-2026-12-04.zip";
const OPENED = "/data/cache/documents/2/document";

const platform = vi.hoisted(() => ({
  saveFile: vi.fn(async (_options: { defaultPath: string }, write: (path: string) => Promise<unknown>) => {
    await write("/data/cache/documents/1/vaultime-backup-2026-12-04.zip");
    return "vaultime-backup-2026-12-04.zip";
  }),
  openFile: vi.fn<() => Promise<OpenedFile | null>>(),
}));
vi.mock("@/lib/platform", async (original) => {
  const actual = await original<{ CAN: typeof Can }>();
  return {
    ...actual,
    ...platform,
    PHONE: true,
    DEVICE: "device",
    ANY_DEVICE: "device",
    CAN: { ...actual.CAN, useFiles: false, saveFiles: true },
  };
});
const core = vi.hoisted(() => ({
  exportBackupFile: vi.fn(async () => ({ overall_checksum: "saved-checksum" })),
  recordSavedBackup: vi.fn(async () => {}),
  inspectLocalBackup: vi.fn(),
  importLocalBackup: vi.fn(),
  listBackupSnapshots: vi.fn(async () => []),
}));
vi.mock("@/lib/tauri", () => core);
vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));

function backup(): LocalBackupSummary {
  return {
    backup_id: "laptop-backup",
    backup_version: 1,
    created_at: "2026-10-03T12:00:00.000Z",
    app_version: "0.8.0",
    source_device_id: "laptop",
    overall_checksum: "checksum",
    games_count: 7,
    sessions_count: 52,
    assets_count: 7,
    asset_file_count: 7,
    backup_path: OPENED,
    continues_as: null,
  };
}

function renderSection() {
  const library = { refresh: vi.fn(async () => {}), thisDeviceId: "phone", games: [] } as unknown as NonNullable<
    ContextType<typeof LibraryContext>
  >;
  render(
    <SettingsContext.Provider value={fakeSettings({}, { reload: vi.fn(async () => {}), reloads: 0 })}>
      <LibraryContext.Provider value={library}>
        <LocalBackupsSection
          initial={{ autoBackup: true, folder: "", snapshots: [], folderError: null, snapshotsError: null }}
          start={false}
        />
      </LibraryContext.Provider>
    </SettingsContext.Provider>,
  );
}

/** Picks a backup file of a laptop and returns how its copy is let go. */
async function pickLaptopBackup() {
  const release = vi.fn(async () => {});
  platform.openFile.mockResolvedValue({ path: OPENED, name: "laptop.zip", release });
  core.inspectLocalBackup.mockResolvedValue(backup());
  fireEvent.click(screen.getByRole("button", { name: /Restore from a file/ }));
  await screen.findByRole("button", { name: /Replace with this backup/ });
  return release;
}

describe("local backups on a phone", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("saves one file via picker", async () => {
    // A phone offers no folder to change and no switch.
    renderSection();
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.queryByRole("button", { name: "Change" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /Save a backup/ }));
    const path = await screen.findByText("vaultime-backup-2026-12-04.zip");
    expect(path.parentElement!.textContent).toBe("Saved to vaultime-backup-2026-12-04.zip");
    expect(path.className).toContain("font-mono");
    expect(platform.saveFile.mock.calls[0][0].defaultPath).toMatch(/^vaultime-backup-\d{4}-\d{2}-\d{2}\.zip$/);
    expect(core.exportBackupFile).toHaveBeenCalledWith(STAGED);
    expect(core.recordSavedBackup).toHaveBeenCalledWith("saved-checksum", "vaultime-backup-2026-12-04.zip");
  });

  it("offers zips under every type", async () => {
    // A cloud drive gives zip files types of its own.
    renderSection();
    await pickLaptopBackup();
    const [{ filters }] = platform.openFile.mock.calls[0] as unknown as [{ filters: unknown }];
    // The types a phone's picker offers, which platform.test.ts lists.
    expect(filters).toBe((await import("@/lib/platform")).BACKUP_FILES_TO_OPEN);
  });

  it("failed copy lists no backup", async () => {
    platform.saveFile.mockImplementationOnce(async (_options, write) => {
      await write(STAGED);
      throw new Error("the file could not be saved");
    });
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: /Save a backup/ }));
    const section = screen.getByRole("heading", { level: 2, name: "Local backups" }).closest("section")!;
    expect(await within(section).findByText("The file could not be saved")).toBeTruthy();
    expect(core.exportBackupFile).toHaveBeenCalledWith(STAGED);
    expect(core.recordSavedBackup).not.toHaveBeenCalled();
  });

  it("restores file of other device", async () => {
    // A phone never takes the place of another and lets the copy go after.
    renderSection();
    const release = await pickLaptopBackup();
    expect(core.inspectLocalBackup).toHaveBeenCalledWith(OPENED);
    expect(screen.getByText(/never takes the place of another/)).toBeTruthy();
    expect(screen.queryByText(/restart/)).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();

    core.importLocalBackup.mockResolvedValue(backup());
    fireEvent.click(screen.getByRole("button", { name: /Replace with this backup/ }));
    expect(await screen.findByText("Backup restored.")).toBeTruthy();
    expect(core.importLocalBackup).toHaveBeenCalledWith(OPENED, false);
    expect(release).toHaveBeenCalledOnce();
  });

  it("cancel or refusal releases copy", async () => {
    // The player cancels the restore, or the file is no backup.
    renderSection();
    const release = await pickLaptopBackup();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(release).toHaveBeenCalledOnce();

    const refused = vi.fn(async () => {});
    platform.openFile.mockResolvedValue({ path: OPENED, name: "photo.jpg", release: refused });
    core.inspectLocalBackup.mockRejectedValue(new Error("archive error"));
    fireEvent.click(screen.getByRole("button", { name: /Restore from a file/ }));
    await waitFor(() => expect(refused).toHaveBeenCalledOnce());
    expect(screen.queryByRole("button", { name: /Replace with this backup/ })).toBeNull();
  });
});
