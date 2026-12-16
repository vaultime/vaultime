// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_FONT_PX, HEATMAP_MONTHS_BELOW_PX, HOUR_MS } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { UI_LOCALE } from "@/lib/time";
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

/** The days in `root` that a click or Enter opens. */
const openable = (root: HTMLElement) =>
  within(root)
    .getAllByRole("gridcell")
    .filter((cell) => cell.getAttribute("aria-disabled") !== "true");

const WEEKDAY = new Intl.DateTimeFormat(UI_LOCALE, { weekday: "long" });
const MONTH = new Intl.DateTimeFormat(UI_LOCALE, { month: "long" });

/**
 * Checks that the cells of `row` after its header are gridcells for `days`
 * in order, each named for its day, and none drawn hidden, which a webview
 * leaves out of the accessibility tree, as the tests load no styles.
 */
function expectDays(row: HTMLElement, days: Date[]) {
  const cells = [...row.children].filter((cell) => cell.getAttribute("role") !== "rowheader");
  expect(cells.map((cell) => cell.getAttribute("role"))).toEqual(days.map(() => "gridcell"));
  cells.forEach((cell, column) => {
    const day = days[column];
    expect(cell.className).not.toMatch(/\binvisible\b/);
    expect(cell.getAttribute("aria-label")).toMatch(
      new RegExp(`^${WEEKDAY.format(day)},? ${day.getDate()} ${MONTH.format(day)}`),
    );
  });
}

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
    const days = openable(grid);
    expect(days).toHaveLength(332);
    expect(new Set(days.map((day) => day.id)).size).toBe(days.length);
    expect(openable(months[11])).toHaveLength(0);
    // Each calendar's weeks run from Monday, its days in their weekday's column.
    months.forEach((month, index) => {
      const lead = (new Date(2026, index, 1).getDay() + 6) % 7;
      within(month)
        .getAllByRole("row")
        .forEach((week, row) =>
          expectDays(
            week,
            Array.from({ length: 7 }, (_, column) => new Date(2026, index, 1 - lead + row * 7 + column)),
          ),
        );
    });
    expect(within(months[0]).getAllByRole("gridcell")[0].getAttribute("aria-label")).toMatch(/2025, outside January$/);
    expect(within(months[11]).getAllByRole("gridcell", { name: /^Tuesday,? 1 December/ })[0].getAttribute("aria-disabled")).toBe("true");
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
    // Days outside the year and after today stay cells of their row, so each day sits under its week's header.
    const { grid } = show(HEATMAP_MONTHS_BELOW_PX);
    const [header, ...rows] = within(grid).getAllByRole("row");
    const weeks = within(header).getAllByRole("columnheader").length - 1;
    // 29 December 2025 opens the first week, so 5 January stands under the second.
    rows.forEach((row, weekday) =>
      expectDays(
        row,
        Array.from({ length: weeks }, (_, week) => new Date(2025, 11, 29 + week * 7 + weekday)),
      ),
    );
    expect(within(rows[0]).getAllByRole("gridcell")[0].getAttribute("aria-label")).toMatch(
      /^Monday,? 29 December,? 2025, outside 2026$/,
    );
    expect(within(grid).getByRole("gridcell", { name: /^Sunday,? 29 November/ }).getAttribute("aria-label")).toMatch(
      /, still to come$/,
    );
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
    expect(openable(grid)).toHaveLength(28);
    expect(grid.textContent).toContain("30");
  });

  it("keeps days under their weekdays", () => {
    // Days of October stay cells in their row, so 1 November stands under Sunday.
    const { grid } = showMonth();
    const [, ...weeks] = within(grid).getAllByRole("row");
    weeks.forEach((week, row) =>
      expectDays(
        week,
        Array.from({ length: 7 }, (_, column) => new Date(2026, 9, 26 + row * 7 + column)),
      ),
    );
    expect(within(weeks[0]).getAllByRole("gridcell")[0].getAttribute("aria-label")).toMatch(/2026, outside November$/);
    expect(within(weeks[0]).getAllByRole("gridcell")[0].textContent).toBe("");
    expect(within(weeks[0]).getAllByRole("gridcell")[6].textContent).toBe("1");
  });

  it("blanks days before history began", () => {
    // The history began on 19 November, so the days before it neither open nor take the keys.
    const { grid } = showMonth(new Date(2026, 10, 19, 21, 30));
    const days = openable(grid);
    expect(days.map((day) => day.id)).toEqual(
      Array.from({ length: 10 }, (_, index) => `heatmap-2026-11-${19 + index}`),
    );
    // The numbers of the blank days still show, and their names say why they are blank.
    expect(grid.textContent).toContain("18");
    expect(within(grid).getByRole("gridcell", { name: /^Wednesday,? 18 November, before Vaultime began counting$/ })).toBeTruthy();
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
