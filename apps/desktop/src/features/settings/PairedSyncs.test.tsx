// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PHONE_PAIRED_SYNC_MS } from "@/lib/constants";
import { syncPaired } from "./paired-sync";
import { PairedSyncs } from "./PairedSyncs";

vi.mock("./paired-sync", () => ({ syncPaired: vi.fn(async () => {}) }));

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
}

describe("PairedSyncs", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.mocked(syncPaired).mockClear();
  });
  afterEach(() => {
    vi.useRealTimers();
    setVisibility("visible");
  });

  it("syncs while in front", () => {
    render(<PairedSyncs />);
    act(() => void vi.advanceTimersByTime(0));
    expect(syncPaired).toHaveBeenCalledTimes(1);
    act(() => void vi.advanceTimersByTime(PHONE_PAIRED_SYNC_MS));
    expect(syncPaired).toHaveBeenCalledTimes(2);

    // Behind other apps nothing runs, and back in front it syncs at once.
    setVisibility("hidden");
    act(() => void vi.advanceTimersByTime(3 * PHONE_PAIRED_SYNC_MS));
    expect(syncPaired).toHaveBeenCalledTimes(2);
    setVisibility("visible");
    act(() => void vi.advanceTimersByTime(0));
    expect(syncPaired).toHaveBeenCalledTimes(3);
  });
});
