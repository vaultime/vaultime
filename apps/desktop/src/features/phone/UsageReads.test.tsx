// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import * as api from "@/lib/tauri";
import { UsageReads } from "./UsageReads";

vi.mock("@/lib/tauri", () => ({ readUsage: vi.fn() }));
vi.mock("@/lib/platform", () => ({ warn: vi.fn(() => Promise.resolve()) }));

const readUsage = vi.mocked(api.readUsage);

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

function show(refresh: () => Promise<void>) {
  const library = { refresh } as unknown as ContextType<typeof LibraryContext>;
  render(
    <LibraryContext.Provider value={library}>
      <UsageReads />
    </LibraryContext.Provider>,
  );
}

describe("reads of the usage history", () => {
  afterEach(() => {
    vi.clearAllMocks();
    setVisibility("visible");
  });

  it("read each time Vaultime comes to the front and show what they wrote", async () => {
    const refresh = vi.fn(() => Promise.resolve());
    readUsage.mockResolvedValue({ sessions: 0, read_until_ms: 1 });
    show(refresh);
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    expect(refresh).not.toHaveBeenCalled();

    readUsage.mockResolvedValue({ sessions: 1, read_until_ms: 2 });
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(readUsage).toHaveBeenCalledTimes(2);
  });
});
