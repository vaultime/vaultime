// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { PairedDevice } from "@/lib/types";
import { PairWithDialog } from "./PairWithDialog";

const core = vi.hoisted(() => ({
  allowServer: vi.fn(async () => false),
  openAppSettings: vi.fn(async () => {}),
  pairingJoinTyped: vi.fn(async (): Promise<PairedDevice | undefined> => undefined),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), PHONE: true, DEVICE: "device", ANY_DEVICE: "device" }));
vi.mock("@/features/cloud/scan", () => ({ useCameraFrames: () => ({ video: { current: null }, camera: "missing" }) }));

describe("pairing a phone with a computer", () => {
  it("tries again once Nearby devices is allowed, with what was typed", async () => {
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Type the code" }));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "192.168.1.20:41234" } });
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxa" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));
    expect(await screen.findByText("Allow Nearby devices")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open settings" }));
    expect(core.openAppSettings).toHaveBeenCalledOnce();

    core.allowServer.mockResolvedValue(true);
    const again = screen.getByRole("button", { name: "Try again" });
    fireEvent.click(again);
    fireEvent.click(again);
    await waitFor(() => expect(core.pairingJoinTyped).toHaveBeenCalledWith("192.168.1.20:41234", "7k2m 9qxa"));
    expect(core.pairingJoinTyped).toHaveBeenCalledOnce();
    expect(core.allowServer).toHaveBeenLastCalledWith("http://192.168.1.20:41234");
  });
});
