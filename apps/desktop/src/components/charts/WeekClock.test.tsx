// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { formatClockTime, formatHoursMinutes } from "@/lib/time";
import { WeekClock } from "./WeekClock";

describe("the week clock", () => {
  it("names each hour of each weekday with its time, in the regional clock", () => {
    const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
    clock[0][20] = HOUR_MS;
    render(<WeekClock weekClock={clock} />);
    expect(screen.getByRole("group", { name: "Active time by weekday and hour" })).toBeTruthy();
    const from = formatClockTime(new Date(2000, 0, 1, 20));
    const to = formatClockTime(new Date(2000, 0, 1, 21));
    expect(screen.getByRole("img", { name: `Mondays ${from} to ${to}: ${formatHoursMinutes(HOUR_MS)} active` })).toBeTruthy();
    expect(screen.getAllByRole("img", { name: /: no play$/ })).toHaveLength(7 * 24 - 1);
  });
});
