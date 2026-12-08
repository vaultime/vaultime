// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { PAIRING_CHANGED_EVENT } from "@/lib/constants";
import { pairedHint } from "@/lib/pairing";
import type { PairedDevice } from "@/lib/types";
import { PairedDevicesSection } from "./PairedDevicesSection";

const core = vi.hoisted(() => ({
  pairingDevices: vi.fn(async (): Promise<PairedDevice[]> => []),
  pairingSync: vi.fn(async (deviceId: string) => ({ device_id: deviceId, merged: null })),
  pairingRemove: vi.fn(async () => {}),
  pairingUnlock: vi.fn(async () => {}),
  pairingPreviewMerge: vi.fn(),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  }),
}));

const PHONE_GUEST: PairedDevice = {
  device_id: "phone",
  name: "Pixel 9",
  platform: "android",
  role: "guest",
  paired_at: "2026-12-01T10:00:00Z",
  last_sync: "2026-12-03T09:00:00Z",
  last_error: null,
  waiting: null,
  locked: false,
  removed: null,
};
const LAPTOP_HOST: PairedDevice = {
  ...PHONE_GUEST,
  device_id: "laptop",
  name: "Laptop",
  platform: "linux",
  role: "host",
  last_sync: null,
};

function renderSection() {
  const library = { sessions: [], refresh: vi.fn(async () => {}) };
  const onError = vi.fn();
  render(
    <LibraryContext.Provider value={library as unknown as NonNullable<ContextType<typeof LibraryContext>>}>
      <PairedDevicesSection onError={onError} />
    </LibraryContext.Provider>,
  );
  return { library, onError };
}

/** The row of a paired device, by its name. */
const row = async (name: string) => (await screen.findByText(name)).closest("div.border-b") as HTMLElement;

describe("devices at home", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    core.pairingDevices.mockResolvedValue([PHONE_GUEST, LAPTOP_HOST]);
  });

  it("lists the paired devices and syncs only with a host this one dials", async () => {
    renderSection();
    const laptop = await row("Laptop");
    expect(within(laptop).getByText(/Not synced yet/)).toBeTruthy();
    const phone = await row("Pixel 9");
    expect(within(phone).queryByRole("button", { name: "Sync now" })).toBeNull();

    fireEvent.click(within(laptop).getByRole("button", { name: "Sync now" }));
    await waitFor(() => expect(core.pairingSync).toHaveBeenCalledWith("laptop"));
    expect(await screen.findByText("Synced with Laptop. It had nothing new.")).toBeTruthy();
  });

  it("shows how a sync the core ran by itself went", async () => {
    renderSection();
    expect(within(await row("Laptop")).getByText(/Not synced yet/)).toBeTruthy();
    core.pairingDevices.mockResolvedValue([
      PHONE_GUEST,
      { ...LAPTOP_HOST, last_error: "The computer did not answer." },
    ]);
    await act(async () => events.get(PAIRING_CHANGED_EVENT)?.());
    expect(within(await row("Laptop")).getByText(/The last sync failed/)).toBeTruthy();
  });

  it("offers to unlock the pairing key only where the store kept it from a sync", async () => {
    core.pairingDevices.mockResolvedValue([
      { ...PHONE_GUEST, locked: true, last_error: "The store is locked." },
      LAPTOP_HOST,
    ]);
    renderSection();
    expect(within(await row("Laptop")).queryByRole("button", { name: "Unlock" })).toBeNull();
    fireEvent.click(within(await row("Pixel 9")).getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(core.pairingUnlock).toHaveBeenCalled());
    expect(await screen.findByText(/holds this PC's pairing key until it closes/)).toBeTruthy();
    await waitFor(() => expect(core.pairingDevices).toHaveBeenCalledTimes(2));
  });

  it("ends a pairing on this side and says the other side keeps it", async () => {
    renderSection();
    fireEvent.click(within(await row("Pixel 9")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(core.pairingRemove).toHaveBeenCalledWith("phone", "guest"));
    expect(await screen.findByText(/Pixel 9 is no longer paired with this PC/)).toBeTruthy();
  });

  it("says why a sync failed and why a backup waits", () => {
    expect(pairedHint({ ...LAPTOP_HOST, last_error: "The computer did not answer.", waiting: "new_key" })).toBe(
      "Its newest backup brings a key this PC does not know yet, so it waits for you. The last sync failed: The computer did not answer. Not synced yet.",
    );
  });
});
