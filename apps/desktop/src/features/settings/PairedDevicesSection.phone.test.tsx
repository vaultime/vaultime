// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import type { PairedDevice } from "@/lib/types";
import { PairedDevicesSection } from "./PairedDevicesSection";

const DESKTOP_HOST: PairedDevice = {
  device_id: "desktop",
  name: "Desktop",
  platform: "windows",
  role: "host",
  paired_at: "2026-12-01T10:00:00Z",
  last_sync: "2026-12-03T09:00:00Z",
  last_error: null,
  waiting: null,
  locked: false,
  removed: null,
};

const core = vi.hoisted(() => ({
  pairingDevices: vi.fn(async (): Promise<PairedDevice[]> => []),
  pairingSyncAll: vi.fn(async () => {}),
  mayReachHome: vi.fn(async () => false),
  allowHome: vi.fn(async () => false),
  openAppSettings: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), PHONE: true, DEVICE: "device", ANY_DEVICE: "device" }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

function renderSection() {
  const library = { sessions: [], refresh: vi.fn(async () => {}) };
  render(
    <LibraryContext.Provider value={library as unknown as NonNullable<ContextType<typeof LibraryContext>>}>
      <PairedDevicesSection />
    </LibraryContext.Provider>,
  );
}

describe("Devices at home on a phone", () => {
  beforeEach(() => {
    core.pairingDevices.mockResolvedValue([DESKTOP_HOST]);
    core.mayReachHome.mockResolvedValue(false);
    core.allowHome.mockReset().mockResolvedValue(false);
    core.pairingSyncAll.mockClear();
  });

  it("asks for Nearby devices", async () => {
    core.allowHome.mockResolvedValueOnce(true);
    renderSection();
    expect(await screen.findByText("Allow Nearby devices so Vaultime reaches your computer at home.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Allow" }));
    await waitFor(() => expect(core.pairingSyncAll).toHaveBeenCalled());
    expect(screen.queryByText(/Allow Nearby devices so Vaultime reaches/)).toBeNull();
  });

  it("opens settings once refused", async () => {
    renderSection();
    fireEvent.click(await screen.findByRole("button", { name: "Allow" }));
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(core.openAppSettings).toHaveBeenCalled();
    expect(core.pairingSyncAll).not.toHaveBeenCalled();
  });

  it("says settings did not open", async () => {
    core.openAppSettings.mockRejectedValueOnce(new Error("no activity"));
    renderSection();
    fireEvent.click(await screen.findByRole("button", { name: "Allow" }));
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(await screen.findByText(/Opening Android's settings failed: No activity/)).toBeTruthy();
  });

  it("says a failed check", async () => {
    core.mayReachHome.mockRejectedValue(new Error("the phone did not answer localNetwork"));
    renderSection();
    const section = screen.getByRole("heading", { name: "Devices at home" }).closest("section")!;
    expect(
      await within(section).findByText(
        "Vaultime could not tell whether Android lets it reach your computer: The phone did not answer localNetwork",
      ),
    ).toBeTruthy();
  });

  it("stays quiet without a computer", async () => {
    core.pairingDevices.mockResolvedValue([]);
    renderSection();
    await waitFor(() => expect(core.pairingDevices).toHaveBeenCalled());
    expect(core.mayReachHome).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Allow" })).toBeNull();
  });
});
