// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as dialog from "@tauri-apps/plugin-dialog";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import * as api from "@/lib/tauri";
import type { BackupSnapshot, Game, LocalBackupSummary } from "@/lib/types";
import { LocalBackupsSection } from "./LocalBackupsSection";
import { fakeSettings } from "@/test/settings";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => "D:\\Backups\\Laptop") }));
vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({
  inspectLocalBackup: vi.fn(),
  importLocalBackup: vi.fn(),
  listBackupSnapshots: vi.fn(async () => []),
}));

const BACKUP_PATH = "D:\\Backups\\Laptop\\vaultime-backup-20261003T120000Z";

function backup(continuesAs: LocalBackupSummary["continues_as"]): LocalBackupSummary {
  return {
    backup_id: "laptop-backup",
    backup_version: 1,
    created_at: "2026-10-03T12:00:00.000Z",
    app_version: "0.5.0",
    source_device_id: "laptop",
    overall_checksum: "checksum",
    games_count: 7,
    sessions_count: 52,
    assets_count: 7,
    asset_file_count: 7,
    backup_path: BACKUP_PATH,
    continues_as: continuesAs,
  };
}

/** A game of the library, which a restore saves a backup of first. */
const HADES = { id: "hades", title: "Hades" } as Game;

/** The section on a PC with the library and settings around it, and the backups so far. */
function renderSection(snapshots: BackupSnapshot[] = [], games: Game[] = [HADES], snapshotsError: string | null = null) {
  const refresh = vi.fn(async () => {});
  const reload = vi.fn(async () => {});
  const library = { refresh, thisDeviceId: "this-pc", games } as unknown as NonNullable<
    ContextType<typeof LibraryContext>
  >;
  const section = (values: Record<string, string>, reloads: number) => (
    <SettingsContext.Provider value={fakeSettings(values, { reload, reloads })}>
      <LibraryContext.Provider value={library}>
        <LocalBackupsSection
          initial={{ autoBackup: true, folder: "C:\\Backups", snapshots, folderError: null, snapshotsError }}
          start={false}
        />
      </LibraryContext.Provider>
    </SettingsContext.Provider>
  );
  const { rerender } = render(section({}, 0));
  return { refresh, reload, settingsRead: (values: Record<string, string>) => rerender(section(values, 1)) };
}

async function restore() {
  fireEvent.click(screen.getByRole("button", { name: /Restore from a backup/ }));
  fireEvent.click(await screen.findByRole("button", { name: /Replace with this backup/ }));
}

describe("the backups so far", () => {
  it("say a failed listing", async () => {
    renderSection([], [HADES], "The disk is busy");
    expect(screen.getByRole("alert").textContent).toBe("Vaultime could not list the backups: The disk is busy");
    expect(screen.queryByText("No backups saved or restored yet.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("No backups saved or restored yet.")).toBeTruthy();
  });

  it("show each whole path", () => {
    // The path takes a line of its own and wraps instead of shortening.
    const path = "C:\\Users\\kim\\AppData\\Local\\com.vaultime.app\\backups\\vaultime-backup-20261207T091500Z";
    renderSection([
      {
        id: "backup",
        created_at: "2026-12-07T09:15:00.000Z",
        source_device_id: "this-pc",
        checksum: "checksum",
        remote_path: path,
        restore_point_label: null,
      },
    ]);
    expect(screen.getByText("Local backup")).toBeTruthy();
    expect(screen.getByText("This PC")).toBeTruthy();
    const shown = screen.getByText(path);
    expect(shown.className).toContain("font-mono");
    expect(shown.className).toContain("[overflow-wrap:anywhere]");
    expect(shown.className).not.toContain("truncate");
  });
});

describe("restoring a local backup", () => {
  beforeEach(() => {
    vi.mocked(api.importLocalBackup).mockReset();
    vi.mocked(api.inspectLocalBackup).mockReset();
  });

  it("takes over when preview offers", async () => {
    // Everything reads again after the restore.
    const laptop = { device_id: "laptop", name: "Laptop" };
    vi.mocked(api.inspectLocalBackup).mockResolvedValue(backup(laptop));
    vi.mocked(api.importLocalBackup).mockResolvedValue(backup(laptop));
    const { refresh, reload } = renderSection();

    await restore();
    await screen.findByText("Backup restored. This PC continues as Laptop.");
    expect(api.importLocalBackup).toHaveBeenCalledWith(BACKUP_PATH, true);
    expect(reload).toHaveBeenCalled();
    expect(refresh).toHaveBeenCalled();
  });

  it("mentions first backup when needed", async () => {
    // An empty library has nothing for that first backup to keep.
    vi.mocked(api.inspectLocalBackup).mockResolvedValue(backup(null));
    const saved = /saves a backup of what it replaces first/;
    renderSection([], []);
    fireEvent.click(screen.getByRole("button", { name: /Restore from a backup/ }));
    await screen.findByRole("button", { name: /Replace with this backup/ });
    expect(screen.queryByText(saved)).toBeNull();

    cleanup();
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: /Restore from a backup/ }));
    expect(await screen.findByText(saved)).toBeTruthy();
  });

  it("never takes over unoffered", async () => {
    vi.mocked(api.inspectLocalBackup).mockResolvedValue(backup(null));
    vi.mocked(api.importLocalBackup).mockResolvedValue(backup(null));
    const { refresh } = renderSection();

    await restore();
    await screen.findByText("Backup restored.");
    expect(api.importLocalBackup).toHaveBeenCalledWith(BACKUP_PATH, false);
    await waitFor(() => expect(refresh).toHaveBeenCalled());
  });

  it("restores single file backup", async () => {
    // A phone saves its backups as one zip file like this.
    const file = "D:\\Phone\\vaultime-backup-2026-12-04.zip";
    vi.mocked(dialog.open).mockResolvedValueOnce(file);
    vi.mocked(api.inspectLocalBackup).mockResolvedValue({ ...backup(null), backup_path: file });
    vi.mocked(api.importLocalBackup).mockResolvedValue({ ...backup(null), backup_path: file });
    renderSection();

    fireEvent.click(screen.getByRole("button", { name: /Restore from a file/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Replace with this backup/ }));
    await screen.findByText("Backup restored.");
    expect(dialog.open).toHaveBeenLastCalledWith(
      expect.objectContaining({ directory: false, filters: [{ name: "Vaultime backup", extensions: ["zip", "ZIP"] }] }),
    );
    expect(api.inspectLocalBackup).toHaveBeenCalledWith(file);
    expect(api.importLocalBackup).toHaveBeenCalledWith(file, false);
  });

  it("shows a failed pick in the section", async () => {
    // Far down the page, where the player picked the folder.
    vi.mocked(api.inspectLocalBackup).mockRejectedValue("This is not a Vaultime backup.");
    renderSection();

    fireEvent.click(screen.getByRole("button", { name: /Restore from a backup/ }));
    const section = screen.getByRole("heading", { level: 2, name: "Local backups" }).closest("section")!;
    expect((await within(section).findByText("This is not a Vaultime backup.")).getAttribute("role")).toBe("alert");
    expect(screen.queryByRole("button", { name: /Replace with this backup/ })).toBeNull();
  });

  it("shows restored automatic backup setting", async () => {
    // The note that the backup was restored stays.
    vi.mocked(api.inspectLocalBackup).mockResolvedValue(backup(null));
    vi.mocked(api.importLocalBackup).mockResolvedValue(backup(null));
    const { settingsRead } = renderSection();
    expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe("true");

    await restore();
    await screen.findByText("Backup restored.");
    settingsRead({ auto_backup_enabled: "false" });
    expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe("false");
    expect(screen.getByText("Backup restored.")).toBeTruthy();
  });
});
