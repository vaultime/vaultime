// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { open } from "@tauri-apps/plugin-dialog";
import { describe, expect, it, vi } from "vitest";
import { CloudSessionContext, type CloudSessionContextValue } from "@/features/cloud/cloud-context";
import { LibraryContext } from "@/features/library/library-context";
import type { CloudPc, Device, MergePreview, Session } from "@/lib/types";
import { at, session } from "@/test/sessions";
import { OtherPcsSection } from "./OtherPcsSection";

const can = vi.hoisted(() => ({ useFiles: true, saveFiles: true }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), CAN: can }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => null), save: vi.fn() }));

const LAPTOP: CloudPc = {
  device_id: "laptop",
  name: "Laptop",
  backup_id: "6f1c2a4e-1d1b-4b3a-9c1e-2f3a4b5c6d7e",
  backup_created_at: "2026-10-20T10:00:00.000Z",
  sessions_count: 2,
  merged_before: false,
  newer: true,
};

const PREVIEW: MergePreview = {
  backup_path: "",
  backup_created_at: LAPTOP.backup_created_at,
  device_id: "laptop",
  device_name: "Laptop",
  new_sessions: 2,
  copies_here: 0,
  grown_sessions: 0,
  already_here: 0,
  newer_here: 0,
  removed_here: 0,
  running_there: 0,
  failing: 0,
  unknown_keys: false,
  first_merge: true,
  vouched_now: 0,
  own_failing: 0,
  overlapping_manual: 0,
  conflicts: [],
  games: [],
};

function renderSection(
  signedIn: Partial<CloudSessionContextValue> = {},
  { devices = [], sessions = [] }: { devices?: Device[]; sessions?: Session[] } = {},
) {
  const library = { devices, games: [], thisDeviceId: "this", sessions, refresh: vi.fn() } as unknown as ContextType<
    typeof LibraryContext
  >;
  const cloud = {
    enabled: false,
    session: null,
    backupKeyReady: false,
    waitingMerges: [],
    ...signedIn,
  } as unknown as CloudSessionContextValue;
  return render(
    <LibraryContext.Provider value={library}>
      <CloudSessionContext.Provider value={cloud}>
        <OtherPcsSection />
      </CloudSessionContext.Provider>
    </LibraryContext.Provider>,
  );
}

describe("the backups of other devices", () => {
  it("count only sessions that are play", () => {
    const laptop = { id: "laptop", name: "Laptop", merged_at: null } as unknown as Device;
    // Two reads of one evening, of which the second counts nothing.
    const sessions = [
      session(at(2026, 12, 1, 18), 60, { device_id: "laptop" }),
      session(at(2026, 12, 1, 18, 5), 50, { device_id: "laptop", id: "copy", copy_overlap_ms: 50 * 60_000 }),
    ];
    renderSection({}, { devices: [laptop], sessions });
    expect(screen.getByText("1 session")).toBeTruthy();
  });

  it("come from folder or file", () => {
    // A desktop picks either, as it opens files and folders.
    can.useFiles = true;
    can.saveFiles = true;
    renderSection();
    expect(screen.getByRole("button", { name: "Pick a folder" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Pick a file" })).toBeDefined();
  });

  it("come from file on phone", () => {
    // A phone opens no folders, so it names pairing and the cloud too.
    can.useFiles = false;
    can.saveFiles = true;
    renderSection();
    expect(screen.queryByRole("button", { name: "Pick a folder" })).toBeNull();
    expect(screen.getByRole("button", { name: "Pick a file" })).toBeDefined();
    expect(screen.getByText(/pairs with one of them under Devices at home, or from the cloud once cloud backup is on/)).toBeDefined();
  });

  it("open zips of either spelling", async () => {
    can.useFiles = true;
    can.saveFiles = true;
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Pick a file" }));
    await waitFor(() =>
      expect(open).toHaveBeenCalledWith(
        expect.objectContaining({ filters: [{ name: "Vaultime backup", extensions: ["zip", "ZIP"] }] }),
      ),
    );
  });

  it("say why a pick failed", async () => {
    // As when a phone could not copy the picked file through its cache.
    can.useFiles = true;
    can.saveFiles = true;
    vi.mocked(open)
      .mockRejectedValueOnce(new Error("the picked file could not be copied"))
      .mockRejectedValueOnce(new Error("the folder could not be opened"));
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Pick a file" }));
    expect(await screen.findByText("The picked file could not be copied")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Pick a folder" }));
    expect(await screen.findByText("The folder could not be opened")).toBeTruthy();
  });

  it("name pairing and cloud only", () => {
    // No file can be picked in this build.
    can.useFiles = false;
    can.saveFiles = false;
    renderSection();
    expect(screen.queryByRole("button", { name: "Pick a file" })).toBeNull();
    expect(screen.getByText(/pairs with one of them under Devices at home/)).toBeDefined();
  });

  it("release late cloud preview copy", async () => {
    // The preview comes only after Settings closed.
    let previewed: (preview: MergePreview) => void = () => {};
    const discardCloudMerge = vi.fn(() => Promise.resolve());
    const { unmount } = renderSection({
      enabled: true,
      account: { username: "anna" },
      listCloudPcs: () => Promise.resolve([LAPTOP]),
      previewCloudMerge: () => new Promise((resolve) => (previewed = resolve)),
      discardCloudMerge,
    } as unknown as Partial<CloudSessionContextValue>);

    fireEvent.click(await screen.findByRole("button", { name: /^Merge/ }));
    unmount();
    expect(discardCloudMerge).not.toHaveBeenCalled();
    await act(async () => previewed(PREVIEW));
    expect(discardCloudMerge).toHaveBeenCalledWith(LAPTOP.backup_id);
  });

  it("release open preview on close", async () => {
    // Settings closes while the cloud preview shows.
    const discardCloudMerge = vi.fn(() => Promise.resolve());
    const { unmount } = renderSection({
      enabled: true,
      account: { username: "anna" },
      listCloudPcs: () => Promise.resolve([LAPTOP]),
      previewCloudMerge: () => Promise.resolve(PREVIEW),
      discardCloudMerge,
    } as unknown as Partial<CloudSessionContextValue>);

    fireEvent.click(await screen.findByRole("button", { name: /^Merge/ }));
    await screen.findByRole("dialog");
    unmount();
    expect(discardCloudMerge).toHaveBeenCalledWith(LAPTOP.backup_id);
  });
});
