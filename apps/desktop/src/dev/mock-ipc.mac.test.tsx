// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), MAC: true }));

afterEach(() => {
  vi.useRealTimers();
  window.history.replaceState(null, "", "/");
});

describe("the Mac sample", () => {
  it("answers as a Mac", async () => {
    vi.useFakeTimers();
    window.history.replaceState(null, "", "/?palette=1");
    const pressed: KeyboardEvent[] = [];
    window.addEventListener("keydown", (event) => pressed.push(event));
    await import("@/dev/mock-ipc");
    const { invoke } = (window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string) => Promise<unknown> } })
      .__TAURI_INTERNALS__;
    expect(await invoke("get_tracking_diagnostics")).toMatchObject({ controller_detection: "game_controller" });
    vi.advanceTimersByTime(500);
    expect(pressed.map(({ key, metaKey, ctrlKey }) => ({ key, metaKey, ctrlKey }))).toEqual([
      { key: "k", metaKey: true, ctrlKey: false },
    ]);
  });
});
