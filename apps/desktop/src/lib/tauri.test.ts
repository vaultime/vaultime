// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";

/** `protectWindow` with fresh holds, and what it asked the core for. */
async function protection() {
  vi.resetModules();
  const invoke = vi.fn<(command: string, args: { protected: boolean }) => Promise<boolean>>(
    async (_command, args) => args.protected,
  );
  vi.doMock("@tauri-apps/api/core", () => ({ invoke }));
  const { protectWindow, releaseWindowAtStart } = await import("./tauri");
  const asked = () => invoke.mock.calls.map(([, args]) => args.protected);
  return { protectWindow, releaseWindowAtStart, asked, invoke };
}

describe("protecting the window", () => {
  afterEach(() => {
    vi.doUnmock("@tauri-apps/api/core");
    // The next file would otherwise import the copy that called the mock.
    vi.resetModules();
  });

  it("stays on while held", async () => {
    // Each dialog that showed a secret holds it.
    const { protectWindow, asked } = await protection();
    await protectWindow(true);
    await protectWindow(true);
    await protectWindow(false);
    expect(asked()).toEqual([true, true, true]);
    await protectWindow(false);
    expect(asked().at(-1)).toBe(false);
  });

  it("never counts below none", async () => {
    // A stray release leaves the next hold working.
    const { protectWindow, asked } = await protection();
    await protectWindow(false);
    await protectWindow(true);
    expect(asked()).toEqual([false, true]);
  });

  it("asks core in turn", async () => {
    // A release never lands after a later hold.
    const { protectWindow, asked, invoke } = await protection();
    let answer: (kept: boolean) => void = () => {};
    invoke.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    const held = protectWindow(true);
    const released = protectWindow(false);
    const heldAgain = protectWindow(true);
    await Promise.resolve();
    expect(asked()).toEqual([true]);
    answer(true);
    await Promise.all([held, released, heldAgain]);
    expect(asked().at(-1)).toBe(true);
  });

  it("lets go on page reload", async () => {
    const { releaseWindowAtStart, asked } = await protection();
    await releaseWindowAtStart();
    expect(asked()).toEqual([false]);
  });
});

describe("installing an update", () => {
  afterEach(() => {
    vi.doUnmock("@tauri-apps/api/core");
    vi.resetModules();
  });

  it("hands each step on", async () => {
    // The core tells the steps through a channel the call carries.
    vi.resetModules();
    class Channel<T> {
      onmessage: (message: T) => void;
      constructor(onmessage: (message: T) => void) {
        this.onmessage = onmessage;
      }
    }
    const invoke = vi.fn(async (_command: string, args: { onStep: Channel<unknown> }) => {
      args.onStep.onmessage({ step: "downloading", percent: 3 });
      args.onStep.onmessage({ step: "installing" });
      return "0.9.0";
    });
    vi.doMock("@tauri-apps/api/core", () => ({ invoke, Channel }));
    const { installUpdate } = await import("./tauri");
    const steps: unknown[] = [];
    expect(await installUpdate((step) => steps.push(step))).toBe("0.9.0");
    expect(invoke.mock.calls[0][0]).toBe("install_update");
    expect(steps).toEqual([{ step: "downloading", percent: 3 }, { step: "installing" }]);
  });
});
