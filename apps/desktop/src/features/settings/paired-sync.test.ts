// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/tauri";
import { syncPaired } from "./paired-sync";

vi.mock("@/lib/tauri", () => ({ pairingSyncAll: vi.fn() }));
vi.mock("@/lib/platform", () => ({ warn: vi.fn(() => Promise.resolve()) }));

const pairingSyncAll = vi.mocked(api.pairingSyncAll);

/** A sync the test ends, and how many run at once. */
function syncs() {
  let open = 0;
  let most = 0;
  const ends: (() => void)[] = [];
  pairingSyncAll.mockImplementation(() => {
    open += 1;
    most = Math.max(most, open);
    return new Promise((resolve) => {
      ends.push(() => {
        open -= 1;
        resolve([]);
      });
    });
  });
  return { end: () => ends.shift()?.(), most: () => most };
}

describe("syncs with the paired computers", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("never overlap and queue once", async () => {
    // Syncs asked for meanwhile run once together after the one running.
    const run = syncs();
    const first = syncPaired();
    const second = syncPaired();
    const third = syncPaired();
    expect(pairingSyncAll).toHaveBeenCalledTimes(1);

    run.end();
    await vi.waitFor(() => expect(pairingSyncAll).toHaveBeenCalledTimes(2));
    run.end();
    await Promise.all([first, second, third]);
    expect(pairingSyncAll).toHaveBeenCalledTimes(2);
    expect(run.most()).toBe(1);
  });

  it("go on after one that failed", async () => {
    pairingSyncAll.mockRejectedValueOnce(new Error("not at home")).mockResolvedValueOnce([]);
    await syncPaired();
    await syncPaired();
    expect(pairingSyncAll).toHaveBeenCalledTimes(2);
  });
});
