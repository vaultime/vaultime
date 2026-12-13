// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { formatClockTime, formatHoursMinutes } from "@/lib/time";
import { WeekClock } from "./WeekClock";

const clock = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
clock[0][20] = HOUR_MS;
const hour = (at: number) => formatClockTime(new Date(2000, 0, 1, at));

describe("the week clock", () => {
  it("names each weekday hour", () => {
    // Each cell gives its time in the regional clock.
    render(<WeekClock weekClock={clock} />);
    expect(screen.getByRole("grid", { name: /^Active time by weekday and hour/ })).toBeTruthy();
    expect(
      screen.getByRole("gridcell", { name: `Mondays ${hour(20)} to ${hour(21)}: ${formatHoursMinutes(HOUR_MS)} active` }),
    ).toBeTruthy();
    expect(screen.getAllByRole("gridcell", { name: /: no play$/ })).toHaveLength(7 * 24 - 1);
  });

  it("moves by keyboard", () => {
    render(<WeekClock weekClock={clock} />);
    const grid = screen.getByRole("grid");
    expect(grid.tabIndex).toBe(0);
    // The keyboard starts at the hour played most.
    fireEvent.keyDown(grid, { key: "ArrowRight" });
    expect(grid.getAttribute("aria-activedescendant")).toBe("week-clock-0-21");
    expect(screen.getByText(`Mondays ${hour(21)} to ${hour(22)}`)).toBeTruthy();
    fireEvent.keyDown(grid, { key: "ArrowDown" });
    fireEvent.keyDown(grid, { key: "End" });
    expect(grid.getAttribute("aria-activedescendant")).toBe("week-clock-1-23");
    fireEvent.keyDown(grid, { key: "ArrowRight" });
    expect(grid.getAttribute("aria-activedescendant")).toBe("week-clock-1-23");
  });

  it("hides its card on Escape", () => {
    render(<WeekClock weekClock={clock} />);
    fireEvent.click(screen.getByRole("gridcell", { name: /^Mondays .*active$/ }));
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByText(`Mondays ${hour(20)} to ${hour(21)}`)).toBeNull();
  });

  describe("once the chart changes size", () => {
    const observed: (() => void)[] = [];
    afterEach(() => {
      vi.unstubAllGlobals();
      observed.length = 0;
    });

    it("hides its card", () => {
      // The place the card was put at no longer holds.
      vi.stubGlobal(
        "ResizeObserver",
        class {
          constructor(report: () => void) {
            observed.push(report);
          }
          observe() {}
          disconnect() {}
        },
      );
      render(<WeekClock weekClock={clock} />);
      fireEvent.click(screen.getByRole("gridcell", { name: /^Mondays .*active$/ }));
      const frame = screen.getByRole("grid").parentElement!;
      // Its first report, with the size the card was placed for, leaves it.
      act(() => observed.forEach((report) => report()));
      expect(screen.getByText(`Mondays ${hour(20)} to ${hour(21)}`)).toBeTruthy();
      Object.defineProperty(frame, "offsetWidth", { configurable: true, value: 640 });
      act(() => observed.forEach((report) => report()));
      expect(screen.queryByText(`Mondays ${hour(20)} to ${hour(21)}`)).toBeNull();
    });
  });

  it("shows a tapped hour", () => {
    render(<WeekClock weekClock={clock} />);
    fireEvent.click(screen.getByRole("gridcell", { name: /^Mondays .*active$/ }));
    expect(screen.getByText(`${formatHoursMinutes(HOUR_MS)} active`)).toBeTruthy();
    expect(screen.getByText(`Mondays ${hour(20)} to ${hour(21)}`)).toBeTruthy();
  });
});
