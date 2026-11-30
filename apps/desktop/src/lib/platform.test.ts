// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";

async function capabilities(demo: boolean) {
  vi.resetModules();
  vi.doMock("./demo", () => ({ DEMO: demo }));
  const { CAN } = await import("./platform");
  return CAN;
}

describe("what a build can do", () => {
  afterEach(() => {
    vi.doUnmock("./demo");
  });

  it("is everything in the desktop app", async () => {
    expect(Object.values(await capabilities(false)).every(Boolean)).toBe(true);
  });

  it("is nothing that leaves the page in the demo", async () => {
    expect(Object.values(await capabilities(true)).some(Boolean)).toBe(false);
  });
});
