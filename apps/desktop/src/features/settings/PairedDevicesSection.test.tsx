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
  pairingRemove: vi.fn(async () => false),
  pairingForget: vi.fn(async () => {}),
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
    core.pairingRemove.mockResolvedValue(false);
  });

  it("syncs only with hosts", async () => {
    // Every paired device shows, and a guest offers no Sync now.
    renderSection();
    const laptop = await row("Laptop");
    expect(within(laptop).getByText(/Not synced yet/)).toBeTruthy();
    const phone = await row("Pixel 9");
    expect(within(phone).queryByRole("button", { name: "Sync now" })).toBeNull();

    fireEvent.click(within(laptop).getByRole("button", { name: "Sync now" }));
    await waitFor(() => expect(core.pairingSync).toHaveBeenCalledWith("laptop"));
    expect(await screen.findByText("Synced with Laptop. It had nothing new.")).toBeTruthy();
  });

  it("shows background sync result", async () => {
    // The core ran the sync by itself and told the page.
    renderSection();
    expect(within(await row("Laptop")).getByText(/Not synced yet/)).toBeTruthy();
    core.pairingDevices.mockResolvedValue([
      PHONE_GUEST,
      { ...LAPTOP_HOST, last_error: "The computer did not answer." },
    ]);
    await act(async () => events.get(PAIRING_CHANGED_EVENT)?.());
    expect(within(await row("Laptop")).getByText(/The last sync failed/)).toBeTruthy();
  });

  it("offers unlock only when locked", async () => {
    // The credential store kept the pairing key from a sync.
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

  it("removes a guest", async () => {
    renderSection();
    fireEvent.click(within(await row("Pixel 9")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(core.pairingRemove).toHaveBeenCalledWith("phone", "guest"));
    expect(
      await screen.findByText(
        "Pixel 9 hears on its next sync that this PC removed it, and the pairing ends there too. Its play that came in stays.",
      ),
    ).toBeTruthy();
  });

  it("says a computer heard at once", async () => {
    core.pairingRemove.mockResolvedValue(true);
    renderSection();
    fireEvent.click(within(await row("Laptop")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(core.pairingRemove).toHaveBeenCalledWith("laptop", "host"));
    expect(await screen.findByText(/Laptop is no longer paired with this PC, on either side/)).toBeTruthy();
  });

  it("forgets an ended pairing", async () => {
    core.pairingDevices.mockResolvedValue([
      { ...PHONE_GUEST, removed: "here" },
      { ...LAPTOP_HOST, removed: "there" },
    ]);
    renderSection();
    const phone = await row("Pixel 9");
    expect(within(phone).getByText(/Removing. It hears so on its next sync/)).toBeTruthy();
    expect(within(phone).queryByRole("button", { name: "Remove" })).toBeNull();
    const laptop = await row("Laptop");
    expect(within(laptop).getByText(/It removed this PC, so the pairing ended here too/)).toBeTruthy();
    expect(within(laptop).queryByRole("button", { name: "Sync now" })).toBeNull();

    fireEvent.click(within(phone).getByRole("button", { name: "Forget now" }));
    await waitFor(() => expect(core.pairingForget).toHaveBeenCalledWith("phone", "guest"));
    expect(await screen.findByText(/If it still lists this PC, remove it there too/)).toBeTruthy();
    fireEvent.click(within(await row("Laptop")).getByRole("button", { name: "Forget" }));
    await waitFor(() => expect(core.pairingForget).toHaveBeenCalledWith("laptop", "host"));
    expect(await screen.findByText("Vaultime forgot Laptop. Its play that came in stays.")).toBeTruthy();
  });

  it("says why sync failed", () => {
    // It also says why the newest backup waits for the player.
    expect(pairedHint({ ...LAPTOP_HOST, last_error: "The computer did not answer.", waiting: "new_key" })).toBe(
      "Its newest backup brings a key this PC does not know yet, so it waits for you. The last sync failed: The computer did not answer. Not synced yet.",
    );
    expect(pairedHint({ ...LAPTOP_HOST, removed: "here", last_error: "The computer did not answer." })).toBe(
      "Removing. Vaultime tells it so the next time it reaches it, and the pairing ends there too. The last try failed: The computer did not answer.",
    );
  });
});
