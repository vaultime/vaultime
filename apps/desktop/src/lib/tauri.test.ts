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

  it("stays on while any dialog that showed a secret still holds it", async () => {
    const { protectWindow, asked } = await protection();
    await protectWindow(true);
    await protectWindow(true);
    await protectWindow(false);
    expect(asked()).toEqual([true, true, true]);
    await protectWindow(false);
    expect(asked().at(-1)).toBe(false);
  });

  it("never counts below none, so a stray release leaves the next hold working", async () => {
    const { protectWindow, asked } = await protection();
    await protectWindow(false);
    await protectWindow(true);
    expect(asked()).toEqual([false, true]);
  });

  it("asks the core in turn, so a release never lands after a later hold", async () => {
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

  it("lets go at the start of a page loaded again", async () => {
    const { releaseWindowAtStart, asked } = await protection();
    await releaseWindowAtStart();
    expect(asked()).toEqual([false]);
  });
});
