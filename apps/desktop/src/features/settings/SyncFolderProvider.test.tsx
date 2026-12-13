// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SettingsContext } from "@/features/settings/settings-context";
import { useSyncFolder } from "@/features/settings/sync-folder-context";
import * as api from "@/lib/tauri";
import type { AutoMerge } from "@/lib/types";
import { fakeSettings } from "@/test/settings";
import { SyncFolderProvider } from "./SyncFolderProvider";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({ mergeDueSyncBackups: vi.fn() }));

function merge(deviceId: string, outcome: AutoMerge["outcome"]): AutoMerge {
  return { device_id: deviceId, name: null, backup_id: `${deviceId}-backup`, outcome, sessions_added: 0, sessions_grown: 0 };
}

/** The provider after `reloads` restores. */
function tree(reloads = 0) {
  return (
    <SettingsContext.Provider value={fakeSettings({}, { reloads })}>
      <SyncFolderProvider>
        <Waiting />
      </SyncFolderProvider>
    </SettingsContext.Provider>
  );
}

function Waiting() {
  const { waiting } = useSyncFolder();
  return <p>Waiting: {waiting.map((each) => each.device_id).join(", ") || "none"}</p>;
}

describe("the hourly look into the sync folder", () => {
  it("merges due backups at start", async () => {
    // The backups that wait for the player stay listed.
    vi.mocked(api.mergeDueSyncBackups).mockResolvedValue([merge("laptop", "merged"), merge("deck", "new_key")]);
    render(tree());

    expect(await screen.findByText("Waiting: deck")).toBeTruthy();
    expect(api.mergeDueSyncBackups).toHaveBeenCalledTimes(1);
  });

  it("looks again after restore", async () => {
    // A restore brought back an older history.
    vi.mocked(api.mergeDueSyncBackups).mockClear().mockResolvedValue([]);
    const { rerender } = render(tree());
    await vi.waitFor(() => expect(api.mergeDueSyncBackups).toHaveBeenCalledTimes(1));
    rerender(tree(1));
    await vi.waitFor(() => expect(api.mergeDueSyncBackups).toHaveBeenCalledTimes(2));
  });
});
