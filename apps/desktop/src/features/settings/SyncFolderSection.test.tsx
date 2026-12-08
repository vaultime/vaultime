// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { SyncFolderContext } from "@/features/settings/sync-folder-context";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { AutoMerge, FolderPc, LocalBackupSummary } from "@/lib/types";
import { SyncFolderSection } from "./SyncFolderSection";
import { fakeSettings } from "@/test/settings";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => "D:\\Dropbox") }));
vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({
  getSyncFolder: vi.fn(),
  setSyncFolder: vi.fn(),
  listSyncFolderPcs: vi.fn(),
  previewSyncMerge: vi.fn(),
  inspectSyncBackup: vi.fn(),
  restoreSyncBackup: vi.fn(),
  discardSyncMerge: vi.fn(async () => {}),
  listBackupSnapshots: vi.fn(async () => []),
}));

const FOLDER = "D:\\Dropbox\\Vaultime";

function pc(deviceId: string, name: string, changes: Partial<FolderPc> = {}): FolderPc {
  return {
    device_id: deviceId,
    name,
    backup_id: `${deviceId}-backup`,
    backup_created_at: "2026-11-16T20:00:00.000Z",
    sessions_count: 12,
    this_pc: false,
    merged_before: false,
    newer: true,
    ...changes,
  };
}

function laptopBackup(): LocalBackupSummary {
  return {
    backup_id: "laptop-backup",
    backup_version: 1,
    created_at: "2026-11-16T20:00:00.000Z",
    app_version: "0.6.0",
    source_device_id: "laptop",
    overall_checksum: "checksum",
    games_count: 7,
    sessions_count: 52,
    assets_count: 7,
    asset_file_count: 7,
    backup_path: "C:\\staging\\laptop\\backup",
    continues_as: { device_id: "laptop", name: "Laptop" },
  };
}

/** The section on a PC with the library and settings around it. */
function renderSection(values: Record<string, string> = {}, waiting: AutoMerge[] = []) {
  const library = {
    sessions: [],
    games: [],
    refresh: vi.fn(async () => {}),
    thisDeviceId: "desktop",
  } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  const onError = vi.fn();
  const settings = fakeSettings(values);
  const tree = (merges: AutoMerge[]) => (
    <SettingsContext.Provider value={settings}>
      <LibraryContext.Provider value={library}>
        <SyncFolderContext.Provider value={{ waiting: merges }}>
          <SyncFolderSection onError={onError} />
        </SyncFolderContext.Provider>
      </LibraryContext.Provider>
    </SettingsContext.Provider>
  );
  const { unmount, rerender } = render(tree(waiting));
  // The merges that wait after the next automatic check.
  const wait = (merges: AutoMerge[]) => rerender(tree(merges));
  return { unmount, wait, onError };
}

describe("the sync folder in Settings", () => {
  beforeEach(() => {
    vi.mocked(api.getSyncFolder).mockReset();
    vi.mocked(api.setSyncFolder).mockReset();
    vi.mocked(api.listSyncFolderPcs).mockReset();
    vi.mocked(api.discardSyncMerge).mockClear();
  });

  it("copies a backup into the folder the player chooses and lists the PCs there", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs)
      .mockResolvedValueOnce([])
      .mockResolvedValue([pc("desktop", "Desktop", { this_pc: true }), pc("laptop", "Laptop")]);
    vi.mocked(api.setSyncFolder).mockResolvedValue(FOLDER);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    expect(await screen.findByText(FOLDER)).toBeTruthy();
    expect(api.setSyncFolder).toHaveBeenCalledWith("D:\\Dropbox");
    expect(screen.getByText("Desktop, this PC")).toBeTruthy();
    expect(screen.getByText(/After the first merge, newer backups come in by themselves/)).toBeTruthy();
    expect(screen.getByText(/Choose the same folder on your other PCs/)).toBeTruthy();
  });

  it("says why a folder that is away cannot be read instead of finding no backups", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockRejectedValue("The sync folder is not there right now.");
    renderSection();

    expect(await screen.findByText("The sync folder is not there right now.")).toBeTruthy();
    expect(screen.getByText(FOLDER)).toBeTruthy();
    expect(screen.queryByText("No backups in the folder yet.")).toBeNull();
  });

  it("shows why this PC's newest backup did not reach the folder beside the backups there", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    const problem = "The newest backup of this PC did not reach the sync folder: the disk is full.";
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([
      pc("desktop", "Desktop", { this_pc: true, problem }),
      pc("laptop", "Laptop"),
    ]);
    renderSection();

    expect(await screen.findByText(problem)).toBeTruthy();
    expect(screen.getByText("Desktop, this PC")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Merge Laptop" })).toBeTruthy();
  });

  it("keeps the other PCs to merge while this one has no backup in the folder yet", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    const problem = "The newest backup of this PC did not reach the sync folder: the folder is read-only.";
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { problem })]);
    renderSection();

    expect(await screen.findByText(problem)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Merge Laptop" })).toBeTruthy();
  });

  it("says no new backup reaches the folder while automatic backups are off", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    renderSection({ [SETTINGS.autoBackup.key]: "false" });

    expect(await screen.findByText(/Automatic backups are off/)).toBeTruthy();
    expect(screen.getByText("No backups in the folder yet.")).toBeTruthy();
  });

  it("merges a PC the first time through the player", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([
      pc("laptop", "Laptop", { merged_before: true, newer: false }),
      pc("deck", "Steam Deck"),
    ]);
    vi.mocked(api.previewSyncMerge).mockRejectedValue(new Error("still syncing"));
    renderSection();

    const merges = await screen.findAllByRole("button", { name: /Merge/ });
    expect(merges).toHaveLength(1);
    fireEvent.click(merges[0]);
    await waitFor(() => expect(api.previewSyncMerge).toHaveBeenCalledWith("deck"));
  });

  it("offers the merge of a merged PC whose newest backup waits for the player", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { merged_before: true })]);
    const waits: AutoMerge = {
      device_id: "laptop",
      name: "Laptop",
      backup_id: "laptop-backup",
      outcome: "new_key",
      sessions_added: 0,
      sessions_grown: 0,
    };
    renderSection({}, [waits]);

    expect(await screen.findByText(/brings a key this PC does not know yet/)).toBeTruthy();
    expect(screen.getByRole("button", { name: /Merge/ })).toBeTruthy();
  });

  it("reads the folder again when a newer backup comes to wait for the player", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs)
      .mockResolvedValueOnce([pc("laptop", "Laptop", { merged_before: true, newer: false })])
      .mockResolvedValue([pc("laptop", "Laptop", { merged_before: true, backup_id: "laptop-newer" })]);
    const { wait } = renderSection();
    expect(await screen.findByRole("button", { name: "Restore Laptop" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Merge/ })).toBeNull();

    act(() =>
      wait([
        {
          device_id: "laptop",
          name: "Laptop",
          backup_id: "laptop-newer",
          outcome: "new_key",
          sessions_added: 0,
          sessions_grown: 0,
        },
      ]),
    );
    expect(await screen.findByRole("button", { name: "Merge Laptop" })).toBeTruthy();
    expect(screen.getByText(/brings a key this PC does not know yet/)).toBeTruthy();
  });

  it("waits no more once the player merged that backup by hand", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { merged_before: true, newer: false })]);
    const waits: AutoMerge = {
      device_id: "laptop",
      name: "Laptop",
      backup_id: "laptop-backup",
      outcome: "new_key",
      sessions_added: 0,
      sessions_grown: 0,
    };
    renderSection({}, [waits]);

    // The row's buttons name its PC.
    expect(await screen.findByRole("button", { name: "Restore Laptop" })).toBeTruthy();
    expect(screen.queryByText(/brings a key this PC does not know yet/)).toBeNull();
    expect(screen.queryByRole("button", { name: /Merge/ })).toBeNull();
  });

  it("restores a PC's backup and takes over its PC when the preview offers it", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    vi.mocked(api.restoreSyncBackup).mockResolvedValue(laptopBackup());
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Replace with this backup/ }));
    await screen.findByText("Backup restored. This PC continues as Laptop.");
    expect(api.inspectSyncBackup).toHaveBeenCalledWith("laptop");
    expect(api.restoreSyncBackup).toHaveBeenCalledWith("laptop", true);
  });

  it("lets go of a restore preview's copy on every way out of it", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("deck", "Steam Deck"), pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    vi.mocked(api.previewSyncMerge).mockRejectedValue(new Error("still syncing"));
    vi.mocked(api.setSyncFolder).mockResolvedValue(null);
    const { unmount } = renderSection();
    const [deckRestore, laptopRestore] = await screen.findAllByRole("button", { name: /Restore/ });
    const discarded = () => vi.mocked(api.discardSyncMerge).mock.calls.map(([id]) => id);
    const preview = () => screen.findByRole("button", { name: /Replace with this backup/ });

    fireEvent.click(laptopRestore);
    await preview();
    fireEvent.click(deckRestore);
    await waitFor(() => expect(discarded()).toEqual(["laptop"]));
    await preview();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(discarded()).toEqual(["laptop", "deck"]));

    fireEvent.click(laptopRestore);
    await preview();
    fireEvent.click(screen.getAllByRole("button", { name: /Merge/ })[0]);
    await waitFor(() => expect(discarded()).toEqual(["laptop", "deck", "laptop"]));
    await waitFor(() => expect(api.previewSyncMerge).toHaveBeenCalledWith("deck"));

    fireEvent.click(laptopRestore);
    await preview();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await screen.findByText("Not set");
    expect(discarded()).toEqual(["laptop", "deck", "laptop", "laptop"]);
    unmount();
    expect(discarded()).toHaveLength(4);
  });

  it("says when letting go fails", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    vi.mocked(api.discardSyncMerge).mockRejectedValueOnce(new Error("Vaultime could not remove the copy"));
    const { onError } = renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    await screen.findByRole("button", { name: /Replace with this backup/ });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(onError).toHaveBeenCalledWith("Vaultime could not remove the copy"));
  });

  it("lets go of an open preview's copy when Settings closes", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    const { unmount } = renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    await screen.findByRole("button", { name: /Replace with this backup/ });
    expect(api.discardSyncMerge).not.toHaveBeenCalled();
    unmount();
    expect(api.discardSyncMerge).toHaveBeenCalledWith("laptop");
  });

  it("lets go of a preview's copy that comes after Settings closed", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    let inspected: (summary: LocalBackupSummary) => void = () => {};
    vi.mocked(api.inspectSyncBackup).mockReturnValueOnce(new Promise((resolve) => (inspected = resolve)));
    const { unmount } = renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    unmount();
    expect(api.discardSyncMerge).not.toHaveBeenCalled();
    await act(async () => inspected(laptopBackup()));
    expect(api.discardSyncMerge).toHaveBeenCalledWith("laptop");
  });

  it("stops using the folder and leaves its backups there", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { merged_before: true, newer: false })]);
    vi.mocked(api.setSyncFolder).mockResolvedValue(null);
    renderSection();

    expect(await screen.findByText(/Merged\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(await screen.findByText(/The backups stay in the folder/)).toBeTruthy();
    expect(api.setSyncFolder).toHaveBeenCalledWith(null);
    expect(screen.getByText("Not set")).toBeTruthy();
  });
});
