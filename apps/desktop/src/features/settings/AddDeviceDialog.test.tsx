// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { OpenedPairing, PairingStatus } from "@/lib/types";
import { AddDeviceDialog } from "./AddDeviceDialog";

/** What the core says next, by the player's answer so far. */
type Next = (answered: boolean | null) => PairingStatus | null;

const core = vi.hoisted(() => {
  const state = { answered: null as boolean | null, next: (() => ({ state: "open" })) as Next };
  return {
    state,
    protectWindow: vi.fn(async (protect: boolean) => protect),
    pairingOpen: vi.fn(async () => undefined as unknown),
    pairingStatus: vi.fn(async () => state.next(state.answered)),
    pairingAnswer: vi.fn(async (allow: boolean) => {
      state.answered = allow;
    }),
    pairingClose: vi.fn(async () => {}),
  };
});
vi.mock("@/lib/tauri", async (original) => ({
  ...(await original<object>()),
  protectWindow: core.protectWindow,
  pairingOpen: core.pairingOpen,
  pairingStatus: core.pairingStatus,
  pairingAnswer: core.pairingAnswer,
  pairingClose: core.pairingClose,
}));
vi.mock("@/lib/constants", async (original) => ({ ...(await original<object>()), PAIRING_POLL_MS: 1 }));

const OPENED: OpenedPairing = {
  text: "vaultime-pair:1?test",
  rows: ["101", "010", "101"],
  address: "192.168.1.20:41234",
  typed: "7K2M 9QXA 4TRB WJ5N 8HCP 3DYF E6V",
  expires_at: "",
};

function renderDialog(next: (answered: boolean | null) => PairingStatus | null) {
  core.state.answered = null;
  core.state.next = next;
  const onPaired = vi.fn();
  const dialog = (open: boolean) => <AddDeviceDialog open={open} onOpenChange={vi.fn()} onPaired={onPaired} />;
  const view = render(dialog(true));
  return { onPaired, close: () => view.rerender(dialog(false)) };
}

const code = () => screen.queryByRole("img", { name: "Code for your device" });
/** Holds of the window's protection taken and not let go of. */
const held = () => core.protectWindow.mock.calls.reduce((holds, [protect]) => holds + (protect ? 1 : -1), 0);

describe("adding a device", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    core.pairingOpen.mockResolvedValue(OPENED);
  });

  it("shows the code and the typed code only after a click, out of screenshots", async () => {
    renderDialog(() => ({ state: "open" }));
    expect(code()).toBeNull();
    expect(core.pairingOpen).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(code()).not.toBeNull());
    expect(screen.getByText("192.168.1.20:41234")).toBeTruthy();
    expect(screen.getByText("7K2M 9QXA 4TRB WJ5N 8HCP 3DYF E6V")).toBeTruthy();
    await waitFor(() => expect(core.pairingStatus).toHaveBeenCalled());
    expect(held()).toBe(1);
  });

  it("protects the window before the code paints", async () => {
    let protect = () => {};
    core.protectWindow.mockImplementationOnce(() => new Promise((resolve) => (protect = () => resolve(true))));
    renderDialog(() => ({ state: "open" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(core.protectWindow).toHaveBeenCalledWith(true));
    expect(code()).toBeNull();
    expect(screen.queryByText("7K2M 9QXA 4TRB WJ5N 8HCP 3DYF E6V")).toBeNull();
    await act(async () => protect());
    expect(code()).not.toBeNull();
  });

  it("hides the code when unprotected", async () => {
    core.protectWindow.mockRejectedValueOnce(new Error("no window"));
    renderDialog(() => ({ state: "open" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect((await screen.findByRole("alert")).textContent).toContain("so the code stays hidden. No window.");
    expect(code()).toBeNull();
    expect(screen.queryByText("7K2M 9QXA 4TRB WJ5N 8HCP 3DYF E6V")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show anyway" }));
    expect(code()).not.toBeNull();
    expect(screen.getByText("7K2M 9QXA 4TRB WJ5N 8HCP 3DYF E6V")).toBeTruthy();
  });

  it("lifts the protection when the dialog closes before the code shows", async () => {
    let protect = () => {};
    core.protectWindow.mockImplementationOnce(() => new Promise((resolve) => (protect = () => resolve(true))));
    const { close } = renderDialog(() => ({ state: "open" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(core.protectWindow).toHaveBeenCalledWith(true));
    close();
    await act(async () => protect());
    expect(held()).toBe(0);
    expect(core.pairingClose).toHaveBeenCalledOnce();
  });

  it("pairs a device only once the player lets it", async () => {
    const { onPaired } = renderDialog((answered) =>
      answered ? { state: "paired", name: "Pixel 9" } : { state: "asking", name: "Pixel 9", platform: "android", unproven: false },
    );
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("Let Pixel 9 pair?")).toBeTruthy();
    expect(code()).toBeNull();
    await waitFor(() => expect(held()).toBe(0));
    expect(core.pairingAnswer).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Let it pair" }));
    expect(await screen.findByText("Pixel 9 is paired")).toBeTruthy();
    expect(core.pairingAnswer).toHaveBeenCalledWith(true);
    expect(onPaired).toHaveBeenCalledWith("Pixel 9");
  });

  it("flags an unproven device", async () => {
    renderDialog(() => ({ state: "asking", name: "Pixel 9", platform: "android", unproven: true }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("Let the device that says it is Pixel 9 pair?")).toBeTruthy();
    expect(screen.getByText(/could not prove/)).toBeTruthy();
  });

  it("shows the pairing once let in", async () => {
    renderDialog(() => ({ state: "welcoming", name: "Pixel 9" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("Pairing with Pixel 9")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Turn it away" })).toBeNull();
  });

  it("offers no way to turn a device away once the player let it pair", async () => {
    const { onPaired } = renderDialog(() => ({ state: "asking", name: "Pixel 9", platform: "android", unproven: false }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    fireEvent.click(await screen.findByRole("button", { name: "Let it pair" }));
    expect(await screen.findByText("Pairing with Pixel 9")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Turn it away" })).toBeNull();
    expect(core.pairingClose).not.toHaveBeenCalled();
    expect(onPaired).not.toHaveBeenCalled();
  });

  it("ends the code when the player turns a device away or closes the dialog", async () => {
    const asking = renderDialog(() => ({ state: "asking", name: "Pixel 9", platform: "android", unproven: false }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    fireEvent.click(await screen.findByRole("button", { name: "Turn it away" }));
    await waitFor(() => expect(core.pairingAnswer).toHaveBeenCalledWith(false));
    await waitFor(() => expect(core.pairingClose).toHaveBeenCalledOnce());
    asking.close();

    const open = renderDialog(() => ({ state: "open" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(code()).not.toBeNull());
    open.close();
    await waitFor(() => expect(core.pairingClose).toHaveBeenCalledTimes(2));
    expect(held()).toBe(0);
  });

  it("says why a code ended and offers a new one", async () => {
    renderDialog(() => ({ state: "ended", reason: "turned_away" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText(/You turned the device away/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show a new code" }));
    await waitFor(() => expect(core.pairingOpen).toHaveBeenCalledTimes(2));
  });

  it("tells how to pair a known device again", async () => {
    renderDialog(() => ({ state: "ended", reason: "known_device" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText(/where one still lists the other, pick Remove and then Forget now/)).toBeTruthy();
  });

  it("says what failed on this side", async () => {
    renderDialog(() => ({ state: "failed", message: "Could not keep the paired devices." }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("Could not keep the paired devices.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Show a new code" })).toBeTruthy();
  });
});
