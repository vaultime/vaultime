// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CloudSessionContext } from "@/features/cloud/cloud-context";
import { LEDGER_KEY_CHANGED_EVENT } from "@/lib/constants";
import type { LedgerKeyState, ThisPc } from "@/lib/types";
import { ThisPcSection } from "./ThisPcSection";

function thisPc(key: LedgerKeyState): ThisPc {
  return {
    device_id: "this-pc",
    name: "Desk",
    fresh: false,
    key,
    copied_from: null,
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
  const onError = vi.fn();
  const cloud = { account: null, describeDevice: vi.fn() } as unknown as NonNullable<ContextType<typeof CloudSessionContext>>;
  render(
    <CloudSessionContext.Provider value={cloud}>
      <ThisPcSection onError={onError} />
    </CloudSessionContext.Provider>,
  );
  return { onError };
}

describe("ThisPcSection", () => {
  beforeEach(() => {
    core.getThisPc.mockReset();
    core.unlockLedgerKey.mockReset();
    core.signWithNewKey.mockReset();
  });

  it("names the PC it was copied from", async () => {
    core.getThisPc.mockResolvedValue({ ...thisPc("ready"), copied_from: "Laptop" });
    renderSection();
    expect(await screen.findByText(/started from a copy of Laptop's data folder/)).toBeTruthy();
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

  it("offers a new key after a failed unlock", async () => {
    core.getThisPc.mockResolvedValue(thisPc("waiting"));
    core.unlockLedgerKey.mockRejectedValue({ kind: "locked", message: "The store stayed locked." });
    core.signWithNewKey.mockResolvedValue(thisPc("ready"));
    const { onError } = renderSection();
    const unlock = await screen.findByRole("button", { name: "Unlock" });
    await act(async () => fireEvent.click(unlock));
    expect(onError).toHaveBeenLastCalledWith("The store stayed locked.");
    expect(screen.getByText(/confirm it/)).toBeTruthy();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Sign with a new key" })));
    expect(core.signWithNewKey).toHaveBeenCalledOnce();
    expect(screen.queryByText("Key")).toBeNull();
  });

  it("reloads when the key reads", async () => {
    core.getThisPc.mockResolvedValueOnce(thisPc("waiting")).mockResolvedValue(thisPc("ready"));
    renderSection();
    expect(await screen.findByText(/credential store is locked/)).toBeTruthy();
    await act(async () => events.get(LEDGER_KEY_CHANGED_EVENT)?.());
    expect(screen.queryByText(/credential store is locked/)).toBeNull();
  });
});
