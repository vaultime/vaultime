// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { openPrivacySettings } from "@/lib/platform";
import type { BackupSnapshot } from "@/lib/types";
import { LocalBackupsSection } from "./LocalBackupsSection";
import { fakeSettings } from "@/test/settings";

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  MAC: true,
  openPrivacySettings: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({ listBackupSnapshots: vi.fn(async () => []) }));

/** The entry of automatic backups that failed, as the core lists it first. */
function failed(refused: boolean): BackupSnapshot {
  return {
    id: "failed-2026-12-08 09:00:00",
    created_at: "2026-12-08 09:00:00",
    source_device_id: null,
    checksum: "",
    remote_path: "/Users/kim/Documents/Backups",
    restore_point_label: "Automatic backup failed: macOS does not let Vaultime open the folder for automatic backups",
    ...(refused && { refused_by_system: true }),
  };
}

function renderSection(snapshots: BackupSnapshot[]) {
  const library = { refresh: vi.fn(), thisDeviceId: "this-mac", games: [] } as unknown as NonNullable<
    ContextType<typeof LibraryContext>
  >;
  render(
    <SettingsContext.Provider value={fakeSettings({})}>
      <LibraryContext.Provider value={library}>
        <LocalBackupsSection initial={{ autoBackup: true, folder: "/Users/kim/Documents/Backups", snapshots, folderError: null, snapshotsError: null }} start={false} onError={vi.fn()} />
      </LibraryContext.Provider>
    </SettingsContext.Provider>,
  );
}

describe("Mac backup folder", () => {
  it("offers privacy settings when refused", () => {
    renderSection([failed(true)]);
    fireEvent.click(screen.getByRole("button", { name: "Open Privacy settings" }));
    expect(openPrivacySettings).toHaveBeenCalledOnce();
  });

  it("hides privacy settings otherwise", () => {
    renderSection([failed(false)]);
    expect(screen.queryByRole("button", { name: "Open Privacy settings" })).toBeNull();
  });
});
