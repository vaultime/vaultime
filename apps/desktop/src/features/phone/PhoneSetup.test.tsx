// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ANDROID_LAUNCHER } from "@/lib/constants";
import { syncPaired } from "@/features/settings/paired-sync";
import * as api from "@/lib/tauri";
import type { Game, PhoneApp } from "@/lib/types";
import { PhoneSetupGate } from "./PhoneSetup";

vi.mock("@/lib/tauri", () => ({
  usageAccess: vi.fn(),
  openUsageAccess: vi.fn(),
  openAppInfo: vi.fn(),
  listGames: vi.fn(),
  listPhoneApps: vi.fn(),
  addPhoneGames: vi.fn(),
  readUsage: vi.fn(),
}));
vi.mock("@/lib/platform", () => ({
  CAN: { pairDevices: true },
  DEVICE: "device",
  warn: vi.fn(() => Promise.resolve()),
}));
vi.mock("@/features/settings/paired-sync", () => ({ syncPaired: vi.fn(() => Promise.resolve()) }));

const mocked = vi.mocked(api);

const apps: PhoneApp[] = [
  { package: "com.example.drift", label: "Drift", game: true, in_library: false },
  { package: "com.example.puzzle", label: "Puzzle", game: true, in_library: false },
  { package: "com.example.notes", label: "Notes", game: false, in_library: false },
];

const phoneGame = { id: "drift", launcher_source: ANDROID_LAUNCHER, origin_device_id: null } as Game;

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

describe("the setup of a phone", () => {
  beforeEach(() => {
    mocked.openUsageAccess.mockResolvedValue(undefined);
    mocked.listPhoneApps.mockResolvedValue(apps);
    mocked.addPhoneGames.mockResolvedValue([phoneGame]);
    mocked.readUsage.mockResolvedValue({ sessions: 2, read_until_ms: 1, waiting: [] });
  });

  afterEach(() => {
    vi.clearAllMocks();
    setVisibility("visible");
  });

  it("lets the library through once usage access and games are there", async () => {
    mocked.usageAccess.mockResolvedValue(true);
    mocked.listGames.mockResolvedValue([phoneGame]);
    render(<PhoneSetupGate>Library</PhoneSetupGate>);
    expect(await screen.findByText("Library")).toBeTruthy();
  });

  it("asks for usage access, checks again on the way back and then asks for games", async () => {
    mocked.usageAccess.mockResolvedValue(false);
    mocked.listGames.mockResolvedValue([]);
    render(<PhoneSetupGate>Library</PhoneSetupGate>);
    fireEvent.click(await screen.findByRole("button", { name: "Give usage access" }));
    await vi.waitFor(() => expect(mocked.openUsageAccess).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/Allow restricted settings/)).toBeTruthy();
    // Android 15 and later hold usage access back for an app installed from a file.
    mocked.openAppInfo.mockResolvedValue(undefined);
    fireEvent.click(screen.getByRole("button", { name: "Open App info" }));
    await vi.waitFor(() => expect(mocked.openAppInfo).toHaveBeenCalledTimes(1));

    mocked.usageAccess.mockResolvedValue(true);
    await act(async () => {
      setVisibility("hidden");
      setVisibility("visible");
    });
    expect(await screen.findByRole("heading", { name: "Pick your games" })).toBeTruthy();
    // A device set up again pairs or joins first, so no day counts twice.
    expect(screen.getByText(/Setting Vaultime up again on this device\? Tap Not now/)).toBeTruthy();
    // The apps that call themselves games start picked, every app on request.
    await screen.findByRole("button", { name: "Drift" });
    expect(screen.queryByText("Notes")).toBeNull();
    fireEvent.click(screen.getByRole("checkbox", { name: /Show every app/ }));
    expect(screen.getByText("Notes")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Puzzle" }));

    fireEvent.click(screen.getByRole("button", { name: "Add 1 game" }));
    expect(await screen.findByText("Library")).toBeTruthy();
    expect(mocked.addPhoneGames).toHaveBeenCalledWith([{ package: "com.example.drift", label: "Drift" }]);
    expect(mocked.readUsage).toHaveBeenCalledTimes(1);
    // The read goes the way of every read, so its play reaches the paired computers.
    expect(syncPaired).toHaveBeenCalledOnce();
  });

  it("adds only the picks the list shows", async () => {
    mocked.usageAccess.mockResolvedValue(true);
    mocked.listGames.mockResolvedValue([]);
    render(<PhoneSetupGate>Library</PhoneSetupGate>);
    await screen.findByRole("button", { name: "Drift" });
    const everyApp = screen.getByRole("checkbox", { name: /Show every app/ });
    fireEvent.click(everyApp);
    fireEvent.click(screen.getByRole("button", { name: "Notes" }));
    expect(screen.getByRole("button", { name: "Add 3 games" })).toBeTruthy();

    fireEvent.click(everyApp);
    fireEvent.click(screen.getByRole("button", { name: "Add 2 games" }));
    expect(await screen.findByText("Library")).toBeTruthy();
    expect(mocked.addPhoneGames).toHaveBeenCalledWith([
      { package: "com.example.drift", label: "Drift" },
      { package: "com.example.puzzle", label: "Puzzle" },
    ]);
  });

  it("keeps Show every app ticked while the list loads", async () => {
    let listed: (found: PhoneApp[]) => void = () => {};
    mocked.listPhoneApps.mockReturnValue(new Promise((resolve) => (listed = resolve)));
    mocked.usageAccess.mockResolvedValue(true);
    mocked.listGames.mockResolvedValue([]);
    render(<PhoneSetupGate>Library</PhoneSetupGate>);
    fireEvent.click(await screen.findByRole("checkbox", { name: /Show every app/ }));
    await act(async () => listed(apps));
    expect(screen.getByRole("button", { name: "Notes" })).toBeTruthy();
  });

  it("can wait for the next start", async () => {
    mocked.usageAccess.mockResolvedValue(false);
    mocked.listGames.mockResolvedValue([]);
    render(<PhoneSetupGate>Library</PhoneSetupGate>);
    fireEvent.click(await screen.findByRole("button", { name: "Not now" }));
    expect(screen.getByText("Library")).toBeTruthy();
  });

  it("shows the library when the phone cannot be asked", async () => {
    mocked.usageAccess.mockRejectedValue(new Error("no plugin"));
    render(<PhoneSetupGate>Library</PhoneSetupGate>);
    expect(await screen.findByText("Library")).toBeTruthy();
  });
});
