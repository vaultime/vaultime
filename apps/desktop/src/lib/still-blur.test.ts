// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { coverRect, stillBlurSize } from "./still-blur";

describe("stillBlurSize", () => {
  it("draws strong blur small", () => {
    // The blur is a few of the small canvas's pixels wide.
    const size = stillBlurSize({ width: 1440, height: 900 }, 44, 1);
    expect([size.width, size.height]).toEqual([65, 41]);
    expect(size.radius).toBeCloseTo(2);
  });

  it("stays sharp without blur", () => {
    // It draws at the screen's pixels.
    expect(stillBlurSize({ width: 1440, height: 900 }, 0, 2)).toEqual({ width: 2880, height: 1800, radius: 0 });
  });

  it("faint blur never exceeds box", () => {
    expect(stillBlurSize({ width: 300, height: 200 }, 1, 2)).toEqual({ width: 300, height: 200, radius: 1 });
  });

  it("keeps at least one pixel", () => {
    // The box is too small to see.
    const size = stillBlurSize({ width: 3, height: 3 }, 64, 1);
    expect([size.width, size.height]).toEqual([1, 1]);
  });
});

describe("coverRect", () => {
  it("covers box past each edge", () => {
    // The image keeps its shape.
    const rect = coverRect({ width: 65, height: 41 }, { width: 600, height: 900 }, 4);
    // Four pixels past the left and right edges, the height cut as object-cover does.
    expect(rect.x).toBe(-4);
    expect(rect.width).toBe(73);
    expect(rect.height / rect.width).toBeCloseTo(900 / 600);
    expect(rect.y).toBeCloseTo((41 - rect.height) / 2);
    expect(rect.y + rect.height).toBeGreaterThan(41 + 4);
  });

  it("lays wide image past edges", () => {
    // It reaches past the top and bottom by the margin.
    const rect = coverRect({ width: 40, height: 40 }, { width: 1920, height: 1080 }, 4);
    expect(rect.y).toBe(-4);
    expect(rect.x).toBeLessThan(-4);
  });

  it("fills box exactly without margin", () => {
    expect(coverRect({ width: 2880, height: 1800 }, { width: 1440, height: 900 }, 0)).toEqual({
      x: 0,
      y: 0,
      width: 2880,
      height: 1800,
    });
  });
});
