// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_FONT_PX, HEATMAP_MONTHS_BELOW_PX, HOUR_MS } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { MonthHeatmap, YearHeatmap } from "./YearHeatmap";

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
  it("narrow box shows month calendars", () => {
    // Each calendar holds a week to a row.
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
    expect(within(firstWeek).getAllByRole("gridcell").findIndex((day) => day.id)).toBe(3);
    // Every day up to today, once.
    const days = within(grid).getAllByRole("gridcell", { name: /./ });
    expect(days).toHaveLength(332);
    expect(new Set(days.map((day) => day.id)).size).toBe(days.length);
    expect(within(months[11]).queryAllByRole("gridcell", { name: /./ })).toHaveLength(0);
  });

  it("says days open the journal", () => {
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX);
    press(grid, "End");
    expect(screen.getByText("Enter opens this day in the journal")).toBeTruthy();
    fireEvent.mouseEnter(document.getElementById("heatmap-2026-11-20")!);
    expect(screen.getByText("Click to open this day in the journal")).toBeTruthy();
  });

  it("moves by keyboard in months", () => {
    // Left and right go along a week's row, up and down between weeks.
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

  it("keeps days under their weeks", () => {
    // Blank days stay cells of their row, so each day sits under its week's header.
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX);
    const [header, ...rows] = within(grid).getAllByRole("row");
    const weeks = within(header).getAllByRole("columnheader").length - 1;
    for (const row of rows) expect(within(row).getAllByRole("gridcell")).toHaveLength(weeks);
    // 29 December 2025 opens the first week, so 5 January stands under the second.
    expect(within(rows[0]).getAllByRole("gridcell")[1].getAttribute("aria-label")).toMatch(/5 January/);
    expect(within(rows[3]).getAllByRole("gridcell")[0].getAttribute("aria-label")).toMatch(/1 January/);
  });

  it("wide box shows week columns", () => {
    // Days run down each week, so left goes back a week and up a day.
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX);
    expect(within(grid).queryAllByRole("rowgroup")).toHaveLength(0);
    press(grid, "End");
    press(grid, "ArrowLeft");
    expect(at(grid)).toBe("heatmap-2026-11-21");
    press(grid, "ArrowUp");
    expect(at(grid)).toBe("heatmap-2026-11-20");
  });

  it("larger text takes month calendars", () => {
    // A phone's larger text leaves the weeks too little room.
    const real = window.getComputedStyle.bind(window);
    vi.spyOn(window, "getComputedStyle").mockImplementation(
      (element) => ({ ...real(element), fontSize: `${DEFAULT_FONT_PX * 2}px` }) as CSSStyleDeclaration,
    );
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX * 2 - 1);
    expect(within(grid).getAllByRole("rowgroup")).toHaveLength(12);
  });

  it("opens clicked day", () => {
    // The day is lit by its time played, not drawn as empty.
    const { grid, onOpenDay } = show(HEATMAP_MONTHS_BELOW_PX - 1);
    const day = within(grid).getByRole("gridcell", { name: /20 November/ });
    fireEvent.click(day);
    expect(onOpenDay).toHaveBeenCalledWith(new Date(2026, 10, 20));
    expect(day.className).not.toContain("bg-raised");
  });
});

describe("the month heatmap", () => {
  /** November 2026 as of the 28th, whatever the width of its box. */
  function showMonth(beganOn: Date | null = null) {
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(HEATMAP_MONTHS_BELOW_PX * 2);
    const onOpenDay = vi.fn();
    render(
      <MonthHeatmap
        year={2026}
        month={10}
        beganOn={beganOn}
        days={new Map<string, BucketPlay>()}
        played={played}
        now={NOW}
        labelOf={() => ({ title: "Game", color: "red" })}
        onOpenDay={onOpenDay}
      />,
    );
    return { grid: screen.getByRole("grid"), onOpenDay };
  }

  it("shows one numbered month", () => {
    // 1 November 2026 is a Sunday, the last day of its week.
    const { grid } = showMonth();
    expect(grid.getAttribute("aria-label")).toMatch(/^Time played on every day of November 2026\./);
    const rows = within(grid).getAllByRole("row");
    expect(within(rows[0]).getAllByRole("columnheader").map((day) => day.textContent)).toEqual([
      "Mon",
      "Tue",
      "Wed",
      "Thu",
      "Fri",
      "Sat",
      "Sun",
    ]);
    // Every day up to today can be opened, and the rest show their numbers.
    expect(within(grid).getAllByRole("gridcell", { name: /./ })).toHaveLength(28);
    expect(grid.textContent).toContain("30");
  });

  it("keeps days under their weekdays", () => {
    // Blank cells stay in their row, so 1 November stands under Sunday.
    const { grid } = showMonth();
    const [, ...weeks] = within(grid).getAllByRole("row");
    for (const week of weeks) expect(within(week).getAllByRole("gridcell")).toHaveLength(7);
    expect(within(weeks[0]).getAllByRole("gridcell")[6].getAttribute("aria-label")).toMatch(/^Sunday,? 1 November/);
    expect(within(weeks[0]).getAllByRole("gridcell")[6].textContent).toBe("1");
  });

  it("blanks days before history began", () => {
    // The history began on 19 November, so the days before it neither open nor take the keys.
    const { grid } = showMonth(new Date(2026, 10, 19, 21, 30));
    const days = within(grid).getAllByRole("gridcell", { name: /./ });
    expect(days.map((day) => day.id)).toEqual(
      Array.from({ length: 10 }, (_, index) => `heatmap-2026-11-${19 + index}`),
    );
    // The numbers of the blank days still show.
    expect(grid.textContent).toContain("18");
    press(grid, "Home");
    expect(at(grid)).toBe("heatmap-2026-11-19");
    press(grid, "ArrowLeft");
    expect(at(grid)).toBe("heatmap-2026-11-19");
  });

  it("keeps the keys in its month", () => {
    const { grid, onOpenDay } = showMonth();
    press(grid, "Home");
    expect(at(grid)).toBe("heatmap-2026-11-01");
    press(grid, "ArrowUp");
    expect(at(grid)).toBe("heatmap-2026-11-01");
    press(grid, "ArrowDown");
    expect(at(grid)).toBe("heatmap-2026-11-08");
    press(grid, "End");
    expect(at(grid)).toBe("heatmap-2026-11-28");
    press(grid, "Enter");
    expect(onOpenDay).toHaveBeenCalledWith(new Date(2026, 10, 28));
  });
});
