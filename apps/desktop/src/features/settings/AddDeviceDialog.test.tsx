// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { OpenedPairing, PairingStatus } from "@/lib/types";
import { AddDeviceDialog } from "./AddDeviceDialog";

/** What the core says next, by the player's answer so far. */
type Next = (answered: boolean | null) => PairingStatus | null;

const core = vi.hoisted(() => {
  const state = { answered: null as boolean | null, next: (() => ({ state: "open" })) as Next };
  return {
    state,
    protectWindow: vi.fn(async (protect: boolean) => void protect),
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
    await waitFor(() => expect(core.protectWindow).toHaveBeenLastCalledWith(true));
    await waitFor(() => expect(core.pairingStatus).toHaveBeenCalled());
  });

  it("pairs a device only once the player lets it", async () => {
    const { onPaired } = renderDialog((answered) =>
      answered ? { state: "paired", name: "Pixel 9" } : { state: "asking", name: "Pixel 9", platform: "android" },
    );
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("Let Pixel 9 pair?")).toBeTruthy();
    expect(code()).toBeNull();
    await waitFor(() => expect(core.protectWindow).toHaveBeenLastCalledWith(false));
    expect(core.pairingAnswer).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Let it pair" }));
    expect(await screen.findByText("Pixel 9 is paired")).toBeTruthy();
    expect(core.pairingAnswer).toHaveBeenCalledWith(true);
    expect(onPaired).toHaveBeenCalledWith("Pixel 9");
  });

  it("ends the code when the player turns a device away or closes the dialog", async () => {
    const asking = renderDialog(() => ({ state: "asking", name: "Pixel 9", platform: "android" }));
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
  });

  it("says why a code ended and offers a new one", async () => {
    renderDialog(() => ({ state: "ended", reason: "tries" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText(/tried the code with a typo too often/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show a new code" }));
    await waitFor(() => expect(core.pairingOpen).toHaveBeenCalledTimes(2));
  });
});
