// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { firstAddressOf, newAttempt } from "@/lib/pairing";
import type { PairedDevice } from "@/lib/types";
import { PairWithDialog } from "./PairWithDialog";

const core = vi.hoisted(() => ({
  pairingJoinTyped: vi.fn<(attempt: string, address: string, typed: string) => Promise<PairedDevice | undefined>>(
    async () => undefined,
  ),
  pairingCancelJoin: vi.fn(async () => true),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));

const HOST: PairedDevice = {
  device_id: "desktop",
  name: "Desktop",
  platform: "windows",
  role: "host",
  paired_at: "2026-12-03T01:00:00Z",
  last_sync: null,
  last_error: null,
  waiting: null,
  locked: false,
  removed: null,
};

function typeAndPair(address: string, code: string) {
  fireEvent.change(screen.getByLabelText("Address"), { target: { value: address } });
  fireEvent.change(screen.getByLabelText("Code"), { target: { value: code } });
  fireEvent.click(screen.getByRole("button", { name: "Pair" }));
}

describe("pairing with another PC", () => {
  beforeEach(() => vi.clearAllMocks());

  it("pairs with typed code", async () => {
    // The address and the code are typed, and the other PC lets it in.
    core.pairingJoinTyped.mockResolvedValue(HOST);
    const onPaired = vi.fn();
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={onPaired} />);
    expect(screen.getByText("Pair with another PC")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Pair" }) as HTMLButtonElement).disabled).toBe(true);

    typeAndPair("192.168.1.20:41234", "7k2m 9qxa");
    await waitFor(() => expect(onPaired).toHaveBeenCalledWith(HOST, false));
    expect(core.pairingJoinTyped).toHaveBeenCalledWith(expect.any(String), "192.168.1.20:41234", "7k2m 9qxa");
  });

  it("cancels a pairing", async () => {
    let finish: (device: PairedDevice) => void = () => {};
    core.pairingJoinTyped.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    core.pairingCancelJoin.mockResolvedValue(false);
    const onPaired = vi.fn();
    const { rerender } = render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={onPaired} />);
    typeAndPair("192.168.1.20:41234", "7k2m 9qxa");
    expect(await screen.findByRole("status")).toBeTruthy();
    expect(core.pairingCancelJoin).not.toHaveBeenCalled();
    rerender(<PairWithDialog open={false} onOpenChange={vi.fn()} onPaired={onPaired} />);
    expect(core.pairingCancelJoin).toHaveBeenCalledExactlyOnceWith(core.pairingJoinTyped.mock.calls[0]?.[0]);
    finish(HOST);
    await waitFor(() => expect(onPaired).toHaveBeenCalledWith(HOST, true));
  });

  it("failed pairing keeps typed code", async () => {
    // It says why the pairing failed.
    core.pairingJoinTyped.mockRejectedValue(new Error("That code has a typo. Check it and try again."));
    render(<PairWithDialog open onOpenChange={vi.fn()} onPaired={vi.fn()} />);
    typeAndPair("192.168.1.20:41234", "7k2m");
    expect(await screen.findByText("That code has a typo. Check it and try again.")).toBeTruthy();
    expect((screen.getByLabelText("Code") as HTMLInputElement).value).toBe("7k2m");
  });

  it("names each attempt anew", () => {
    const [first, second] = [newAttempt(), newAttempt()];
    expect(first).not.toBe(second);
    expect(first).toMatch(/^[0-9a-f]{32}-\d+$/);
  });

  it("reads first scanned address", () => {
    expect(firstAddressOf("vaultime-pair:1?a=192.168.1.20%3A41234%2C10.0.0.5%3A41234&k=x&x=y")).toBe(
      "192.168.1.20:41234",
    );
    expect(firstAddressOf("not a code")).toBeNull();
  });
});
