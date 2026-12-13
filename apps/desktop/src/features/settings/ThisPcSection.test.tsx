// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CloudSessionContext } from "@/features/cloud/cloud-context";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { LEDGER_KEY_CHANGED_EVENT } from "@/lib/constants";
import type { LedgerKeyState, LocalBackupSummary, ThisPc } from "@/lib/types";
import { fakeSettings } from "@/test/settings";
import { ThisPcSection } from "./ThisPcSection";

function thisPc(key: LedgerKeyState): ThisPc {
  return {
    device_id: "this-pc",
    name: "Desk",
    fresh: false,
    key,
    copied_from: null,
    copy_backup: null,
    ledger: {
      key_id: "5f0c".padEnd(64, "0"),
      began_at: null,
      entries: 3,
      covered_sessions: 1,
      missing_sessions: 0,
      broken: false,
      goes_on: true,
    },
  };
}

const core = vi.hoisted(() => ({
  getThisPc: vi.fn(),
  unlockLedgerKey: vi.fn(),
  signWithNewKey: vi.fn(),
  inspectLocalBackup: vi.fn(),
  importLocalBackup: vi.fn(),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  }),
}));

function renderSection() {
  const cloud = { account: null, describeDevice: vi.fn() } as unknown as NonNullable<ContextType<typeof CloudSessionContext>>;
  const library = { refresh: vi.fn(async () => {}), thisDeviceId: "this-pc", games: [] } as unknown as NonNullable<
    ContextType<typeof LibraryContext>
  >;
  render(
    <SettingsContext.Provider value={fakeSettings()}>
      <LibraryContext.Provider value={library}>
        <CloudSessionContext.Provider value={cloud}>
          <ThisPcSection />
        </CloudSessionContext.Provider>
      </LibraryContext.Provider>
    </SettingsContext.Provider>,
  );
}

describe("ThisPcSection", () => {
  beforeEach(() => {
    core.inspectLocalBackup.mockReset();
    core.importLocalBackup.mockReset();
    core.getThisPc.mockReset();
    core.unlockLedgerKey.mockReset();
    core.signWithNewKey.mockReset();
  });

  it("names PC copied from", async () => {
    core.getThisPc.mockResolvedValue({ ...thisPc("ready"), copied_from: "Laptop" });
    renderSection();
    expect(await screen.findByText(/started from a copy of Laptop's data folder/)).toBeTruthy();
  });

  it("continues as copied PC", async () => {
    // Restoring the backup of the copy takes that PC over.
    const path = "C:\\data\\backups\\vaultime-copied-20261208T120000Z";
    const copied = { ...thisPc("ready"), copied_from: "Laptop", copy_backup: path };
    core.getThisPc.mockResolvedValueOnce(copied).mockResolvedValue({ ...thisPc("ready"), name: "Laptop" });
    const backup = {
      backup_id: "copied",
      created_at: "2026-12-08T12:00:00.000Z",
      source_device_id: "laptop",
      games_count: 7,
      sessions_count: 52,
      asset_file_count: 7,
      backup_path: path,
      continues_as: { device_id: "laptop", name: "Laptop", keys: [] },
    } as unknown as LocalBackupSummary;
    core.inspectLocalBackup.mockResolvedValue(backup);
    core.importLocalBackup.mockResolvedValue(backup);
    renderSection();
    const continueAs = await screen.findByRole("button", { name: "Continue as Laptop" });
    await act(async () => fireEvent.click(continueAs));
    expect(core.inspectLocalBackup).toHaveBeenCalledWith(path);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: /Replace with this backup/ })));
    expect(core.importLocalBackup).toHaveBeenCalledWith(path, true);
    expect(screen.getByText("Backup restored. This PC continues as Laptop.")).toBeTruthy();
    expect(screen.queryByText("Started from a copy")).toBeNull();
  });

  it("hides a key in order", async () => {
    core.getThisPc.mockResolvedValue(thisPc("ready"));
    renderSection();
    expect(await screen.findByText("In order")).toBeTruthy();
    expect(screen.queryByText("Key")).toBeNull();
  });

  it("unlocks a waiting key", async () => {
    core.getThisPc.mockResolvedValue(thisPc("waiting"));
    core.unlockLedgerKey.mockResolvedValue(thisPc("ready"));
    renderSection();
    expect(await screen.findByText(/credential store is locked/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Sign with a new key" })).toBeNull();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Unlock" })));
    expect(core.unlockLedgerKey).toHaveBeenCalledOnce();
    expect(screen.queryByText("Key")).toBeNull();
  });

  it("failed unlock offers new key", async () => {
    core.getThisPc.mockResolvedValue(thisPc("waiting"));
    core.unlockLedgerKey.mockRejectedValue({ kind: "locked", message: "The store stayed locked." });
    core.signWithNewKey.mockResolvedValue(thisPc("ready"));
    renderSection();
    const unlock = await screen.findByRole("button", { name: "Unlock" });
    await act(async () => fireEvent.click(unlock));
    const section = screen.getByRole("heading", { level: 2, name: "This PC" }).closest("section")!;
    expect(within(section).getByText("The store stayed locked.")).toBeTruthy();
    expect(screen.getByText(/confirm it/)).toBeTruthy();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Sign with a new key" })));
    expect(core.signWithNewKey).toHaveBeenCalledOnce();
    expect(screen.queryByText("Key")).toBeNull();
    expect(screen.queryByText("The store stayed locked.")).toBeNull();
  });

  it("reloads when the key reads", async () => {
    core.getThisPc.mockResolvedValueOnce(thisPc("waiting")).mockResolvedValue(thisPc("ready"));
    renderSection();
    expect(await screen.findByText(/credential store is locked/)).toBeTruthy();
    await act(async () => events.get(LEDGER_KEY_CHANGED_EVENT)?.());
    expect(screen.queryByText(/credential store is locked/)).toBeNull();
  });
});
