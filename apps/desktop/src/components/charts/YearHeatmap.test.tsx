// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_FONT_PX, HEATMAP_MONTHS_BELOW_PX, HOUR_MS } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { YearHeatmap } from "./YearHeatmap";

const NOW = new Date(2026, 10, 28, 20, 0);
const played = new Map([["2026-11-20", 2 * HOUR_MS]]);

/** Shows 2026 in a box of the given width. */
function show(width: number) {
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(width);
  const onOpenDay = vi.fn();
  render(
    <YearHeatmap
      year={2026}
      days={new Map<string, BucketPlay>()}
      played={played}
      now={NOW}
      labelOf={() => ({ title: "Game", color: "red" })}
      onOpenDay={onOpenDay}
    />,
  );
  return { grid: screen.getByRole("grid"), onOpenDay };
}

const at = (grid: HTMLElement) => grid.getAttribute("aria-activedescendant");
const press = (grid: HTMLElement, key: string) => fireEvent.keyDown(grid, { key });

afterEach(() => {
  vi.restoreAllMocks();
});

describe("the year heatmap", () => {
  it("shows a narrow box the year as month calendars, a week to a row", () => {
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX - 1);
    const months = within(grid).getAllByRole("rowgroup");
    expect(months.map((month) => month.getAttribute("aria-label"))).toEqual([
      "January",
      "February",
      "March",
      "April",
      "May",
      "June",
      "July",
      "August",
      "September",
      "October",
      "November",
      "December",
    ]);
    // 1 January 2026 is a Thursday, the fourth day of a week that starts on Monday.
    const firstWeek = within(months[0]).getAllByRole("row")[0];
    expect([...firstWeek.children].findIndex((day) => day.getAttribute("role") === "gridcell")).toBe(3);
    // Every day up to today, once.
    const days = within(grid).getAllByRole("gridcell");
    expect(days).toHaveLength(332);
    expect(new Set(days.map((day) => day.id)).size).toBe(days.length);
    expect(within(months[11]).queryAllByRole("gridcell")).toHaveLength(0);
  });

  it("says days open the journal", () => {
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX);
    press(grid, "End");
    expect(screen.getByText("Enter opens this day in the journal")).toBeTruthy();
    fireEvent.mouseEnter(document.getElementById("heatmap-2026-11-20")!);
    expect(screen.getByText("Click to open this day in the journal")).toBeTruthy();
  });

  it("moves along a week's row in a month and between weeks up and down", () => {
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX - 1);
    press(grid, "End");
    expect(at(grid)).toBe("heatmap-2026-11-28");
    // The card of the day shows beside it.
    expect(screen.getByText(/28 November/)).toBeTruthy();
    press(grid, "ArrowLeft");
    expect(at(grid)).toBe("heatmap-2026-11-27");
    press(grid, "ArrowUp");
    expect(at(grid)).toBe("heatmap-2026-11-20");
  });

  it("shows a wide box the year as a row of weeks, days down each week", () => {
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX);
    expect(within(grid).queryAllByRole("rowgroup")).toHaveLength(0);
    press(grid, "End");
    press(grid, "ArrowLeft");
    expect(at(grid)).toBe("heatmap-2026-11-21");
    press(grid, "ArrowUp");
    expect(at(grid)).toBe("heatmap-2026-11-20");
  });

  it("takes the month calendars where a phone's larger text leaves too little room for the weeks", () => {
    const real = window.getComputedStyle.bind(window);
    vi.spyOn(window, "getComputedStyle").mockImplementation(
      (element) => ({ ...real(element), fontSize: `${DEFAULT_FONT_PX * 2}px` }) as CSSStyleDeclaration,
    );
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX * 2 - 1);
    expect(within(grid).getAllByRole("rowgroup")).toHaveLength(12);
  });

  it("opens the day that was clicked, by its time played", () => {
    const { grid, onOpenDay } = show(HEATMAP_MONTHS_BELOW_PX - 1);
    const day = within(grid).getByRole("gridcell", { name: /20 November/ });
    fireEvent.click(day);
    expect(onOpenDay).toHaveBeenCalledWith(new Date(2026, 10, 20));
    expect(day.className).not.toContain("bg-raised");
  });
});
