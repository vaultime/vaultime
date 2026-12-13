// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { base64Of, lumaOf } from "./scan";

describe("a camera frame", () => {
  it("turns grey by luminance", () => {
    const rgba = new Uint8ClampedArray([255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]);
    expect([...lumaOf(rgba)]).toEqual([76, 149, 28, 255]);
  });

  it("encodes base64 past one chunk", () => {
    // The frame goes to the core as base64.
    expect(base64Of(new Uint8Array([0, 128, 255]))).toBe("AID/");
    const long = new Uint8Array(0x8000 * 2 + 3).fill(7);
    expect(atob(base64Of(long))).toBe(String.fromCharCode(7).repeat(long.length));
  });
});
