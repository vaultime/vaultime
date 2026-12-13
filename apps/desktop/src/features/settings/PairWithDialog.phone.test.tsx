// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PairedDevice } from "@/lib/types";
import { PairWithDialog } from "./PairWithDialog";

const core = vi.hoisted(() => ({
  allowServer: vi.fn(async () => false),
  openAppSettings: vi.fn(async () => {}),
  pairingJoinTyped: vi.fn(async (): Promise<PairedDevice | undefined> => undefined),
  pairingCancelJoin: vi.fn(async () => true),
  pairingScanCode: vi.fn(async (): Promise<string | null> => null),
  pairingJoinScanned: vi.fn(async (): Promise<PairedDevice | undefined> => undefined),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), PHONE: true, DEVICE: "device", ANY_DEVICE: "device" }));
const camera = vi.hoisted(() => ({
  state: "missing",
  on: false,
  retry: vi.fn(),
  frame: null as null | ((luma: Uint8Array, width: number) => Promise<boolean>),
}));
vi.mock("@/features/cloud/scan", () => ({
  useCameraFrames: (on: boolean, onFrame: (luma: Uint8Array, width: number) => Promise<boolean>) => {
    camera.on = on;
    camera.frame = onFrame;
    return { video: { current: null }, camera: camera.state, retry: camera.retry };
  },
}));

describe("pairing a phone with a computer", () => {
  beforeEach(() => {
    camera.state = "missing";
    camera.retry.mockClear();
    core.allowServer.mockReset().mockResolvedValue(false);
  });

  /** Types an address and a code and asks to pair, so the Nearby step shows. */
  async function refused() {
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Type the code" }));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "192.168.1.20:41234" } });
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxa" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));
    expect(await screen.findByText("Allow Nearby devices")).toBeTruthy();
  }

  it("held camera offers typing", async () => {
    // Another app holds the camera, and Try again starts it once closed.
    camera.state = "held";
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    expect(await screen.findByText(/Another app uses the camera/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(camera.retry).toHaveBeenCalledOnce();
    expect(screen.getByText("You can type the code instead.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Type the code" })).toBeTruthy();
  });

  it("pairs by a scanned code", async () => {
    const text = "vaultime-pair:1?a=192.168.1.20%3A45123&k=key&x=secret";
    const desktop = { device_id: "desktop", name: "Desktop", role: "host" } as PairedDevice;
    core.pairingScanCode.mockResolvedValueOnce(text);
    core.pairingJoinScanned.mockResolvedValueOnce(desktop);
    core.allowServer.mockResolvedValueOnce(true);
    camera.state = "on";
    const onPaired = vi.fn();
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={onPaired} />);
    expect(await act(() => camera.frame!(new Uint8Array(4), 2))).toBe(true);
    await waitFor(() => expect(onPaired).toHaveBeenCalledWith(desktop, false));
    expect(core.allowServer).toHaveBeenCalledWith("http://192.168.1.20:45123");
    expect(core.pairingJoinScanned).toHaveBeenCalledWith(expect.any(String), text);
  });

  it("says a failed question", async () => {
    core.allowServer.mockRejectedValueOnce(new Error("The address is no address at home"));
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Type the code" }));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "192.168.1.20:41234" } });
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxa" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));
    expect(await screen.findByText("The address is no address at home")).toBeTruthy();
    expect(screen.queryByText("Allow Nearby devices")).toBeNull();
    expect(core.pairingJoinTyped).not.toHaveBeenCalled();
  });

  it("retries typed code once allowed", async () => {
    // The player allows Nearby devices in Android's settings first.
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
    await waitFor(() => expect(core.pairingJoinTyped).toHaveBeenCalledWith(expect.any(String), "192.168.1.20:41234", "7k2m 9qxa"));
    expect(core.pairingJoinTyped).toHaveBeenCalledOnce();
    expect(core.allowServer).toHaveBeenLastCalledWith("http://192.168.1.20:41234");
  });

  it("pairs once on a double tap", async () => {
    let answer: (allowed: boolean) => void = () => {};
    core.allowServer.mockImplementation(() => new Promise<boolean>((resolve) => (answer = resolve)));
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Type the code" }));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "192.168.1.20:41234" } });
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxa" } });
    const pair = screen.getByRole("button", { name: "Pair" });
    fireEvent.click(pair);
    fireEvent.click(pair);
    await act(async () => answer(true));
    await waitFor(() => expect(core.pairingJoinTyped).toHaveBeenCalledOnce());
    expect(core.allowServer).toHaveBeenCalledOnce();
  });

  it("closing mid-question pairs nothing", async () => {
    // The dialog closes while Android asks about Nearby devices.
    let answer: (allowed: boolean) => void = () => {};
    core.allowServer.mockImplementation(() => new Promise<boolean>((resolve) => (answer = resolve)));
    const { rerender } = render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Type the code" }));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "192.168.1.20:41234" } });
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxa" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));
    await waitFor(() => expect(core.allowServer).toHaveBeenCalledOnce());
    rerender(<PairWithDialog open={false} onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    await act(async () => answer(true));
    expect(core.pairingJoinTyped).not.toHaveBeenCalled();
  });

  it("says when settings fail", async () => {
    // Android's settings did not open for Nearby devices.
    core.openAppSettings.mockRejectedValueOnce(new Error("no settings app"));
    await refused();
    fireEvent.click(screen.getByRole("button", { name: "Open settings" }));
    expect(await screen.findByText("Android did not open Vaultime's settings: No settings app")).toBeTruthy();
  });

  it("failed question keeps Try again", async () => {
    await refused();
    core.allowServer.mockRejectedValueOnce(new Error("Android did not answer"));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Android did not answer")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Try again" }).hasAttribute("disabled")).toBe(false);
  });

  it("rests the camera while Android asks", async () => {
    let fail: (error: Error) => void = () => {};
    core.pairingScanCode.mockResolvedValueOnce("vaultime-pair:1?a=192.168.1.20%3A45123&k=key&x=secret");
    core.allowServer.mockImplementation(() => new Promise<boolean>((_, reject) => (fail = reject)));
    camera.state = "on";
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    expect(camera.on).toBe(true);
    expect(await act(() => camera.frame!(new Uint8Array(4), 2))).toBe(true);
    expect(camera.on).toBe(false);
    await act(async () => fail(new Error("Android did not answer")));
    expect(await screen.findByText("Android did not answer")).toBeTruthy();
    expect(camera.on).toBe(true);
    expect(core.pairingJoinScanned).not.toHaveBeenCalled();
  });

  it("pairs by the last tap", async () => {
    let answer: (allowed: boolean) => void = () => {};
    core.allowServer.mockImplementation(() => new Promise<boolean>((resolve) => (answer = resolve)));
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Type the code" }));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "192.168.1.20:41234" } });
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxa" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7k2m 9qxb" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));
    await act(async () => answer(true));
    await waitFor(() => expect(core.pairingJoinTyped).toHaveBeenCalledOnce());
    expect(core.pairingJoinTyped).toHaveBeenCalledWith(expect.any(String), "192.168.1.20:41234", "7k2m 9qxb");
    expect(core.allowServer).toHaveBeenCalledOnce();
  });
});
