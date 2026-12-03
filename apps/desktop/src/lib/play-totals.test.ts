// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS, HOURS_PER_DAY, MINUTE_MS } from "@/lib/constants";
import type { PlayTotal } from "@/lib/types";
import { runtimeByHour } from "./play-totals";

const total = (bucket: string, runtimeMs: number): PlayTotal => ({
  bucket,
  game_id: "hades",
  runtime_ms: runtimeMs,
  active_ms: runtimeMs,
  idle_ms: 0,
});

describe("runtimeByHour", () => {
  it("adds every weekday's time up by its hour, the last hour of the day included", () => {
    const hours = runtimeByHour([total("0-21", HOUR_MS), total("5-21", 30 * MINUTE_MS), total("6-23", 20 * MINUTE_MS)]);
    expect(hours).toHaveLength(HOURS_PER_DAY);
    expect(hours[21]).toBe(90 * MINUTE_MS);
    expect(hours[23]).toBe(20 * MINUTE_MS);
    expect(hours.reduce((sum, ms) => sum + ms, 0)).toBe(110 * MINUTE_MS);
  });

  it("leaves out an hour past the day", () => {
    expect(runtimeByHour([total("2-24", HOUR_MS)]).every((ms) => ms === 0)).toBe(true);
  });
});
