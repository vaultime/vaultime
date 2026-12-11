// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";

async function deviceIds(demo: boolean) {
  vi.resetModules();
  vi.doMock("@/lib/demo", () => ({ DEMO: demo }));
  const { devices } = await import("./mock/library");
  return devices.map((device) => device.id);
}

describe("the sample devices", () => {
  afterEach(() => {
    vi.doUnmock("@/lib/demo");
    // The next file would otherwise import the copy built for the demo.
    vi.resetModules();
  });

  it("hold no other PC in the demo", async () => {
    expect(await deviceIds(true)).not.toContain("laptop");
  });

  it("hold the laptop in the app", async () => {
    expect(await deviceIds(false)).toContain("laptop");
  });
});
