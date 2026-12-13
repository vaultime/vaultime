// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { beforeAll, describe, expect, it } from "vitest";
import { pausesWhenUnused, readUsage } from "@/lib/tauri";
import { loadSampleData } from "@/test/app";

// The script that draws the phone screenshots of the store texts.
const script = Object.values(
  import.meta.glob<string>("../../../../scripts/store-pictures.mjs", { query: "?raw", import: "default", eager: true }),
)[0];
const sample = script.match(/^const SAMPLE = "([^"]+)";\r?$/m)?.[1] ?? "";

beforeAll(() => loadSampleData(`?${sample}`));

describe("the sample data of the store pictures", () => {
  it("is phone with made-up games", () => {
    expect(new URLSearchParams(sample).get("mock")).toBe("fictional");
    expect(new URLSearchParams(sample).get("android")).toBe("1");
  });

  // The layout checks measure the line, which the sample data shows otherwise.
  it("Android never pauses Vaultime", async () => {
    // So Home shows no line about it.
    expect(await pausesWhenUnused()).toBe(false);
  });

  it("holds no play back", async () => {
    // So Home names no game just played.
    expect((await readUsage()).waiting).toEqual([]);
  });
});
