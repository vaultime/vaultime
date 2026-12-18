// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AXIS_LABEL_GAP_PX, HOUR_MS } from "@/lib/constants";
import { toDayKey } from "@/lib/time";
import { PlayBars, type PlayPoint } from "./PlayBars";

const DAYS = 30;
// Each name takes this much room under the chart.
const NAME_PX = 40;

/** Thirty days to 28 November 2026, a Saturday, played on the 20th and on the last day. */
const POINTS: PlayPoint[] = Array.from({ length: DAYS }, (_, index) => {
  const day = new Date(2026, 10, 28 - (DAYS - 1 - index));
  const played = day.getDate() === 20 || index === DAYS - 1;
  return {
    key: toDayKey(day),
    label: `${day.getDate()}.${day.getMonth() + 1}.`,
    name: `Day ${day.getDate()}.${day.getMonth() + 1}.`,
    activeMs: played ? HOUR_MS : 0,
    idleMs: 0,
    mark: day.getDay() === 1,
  };
});

/**
 * Lays the axis out as wide as `width`, each name centered under its column
 * and the last at the end, as the browser does with the chart's grid.
 */
function layOut(width: number) {
  const pitch = width / DAYS;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const rect = (left: number, right: number) => ({ left, right, width: right - left, top: 0, bottom: 10, height: 10, x: left, y: 0 }) as DOMRect;
    if (this.tagName === "FIGCAPTION") return rect(0, width);
    if (this.dataset.name === undefined) return rect(0, 0);
    const column = Number(this.style.gridColumnStart) - 1;
    if (column === DAYS - 1) return rect(width - NAME_PX, width);
    const center = (column + 0.5) * pitch;
    return rect(center - NAME_PX / 2, center + NAME_PX / 2);
  });
}

function show(width = 600) {
  layOut(width);
  const onOpenDay = vi.fn();
  render(<PlayBars points={POINTS} label="Time on each day" axis="marks" lastLabel="Today" empty="Nothing" onOpenDay={onOpenDay} />);
  const names = () =>
    [...document.querySelectorAll<HTMLElement>("figcaption [data-name]")]
      .filter((name) => !name.className.includes("invisible"))
      .map((name) => name.textContent);
  return { grid: screen.getByRole("grid"), onOpenDay, names };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("the bars of a game's days", () => {
  it("gives every day a slot", () => {
    const { grid } = show();
    const days = within(grid).getAllByRole("gridcell");
    expect(days).toHaveLength(DAYS);
    // A day without play draws its slot all the same.
    expect(days.every((day) => day.className.includes("bg-glint/4"))).toBe(true);
  });

  it("marks the day pointed at", () => {
    const { grid } = show();
    const day = within(grid).getByRole("gridcell", { name: /^Day 18\.11\./ });
    fireEvent.mouseMove(day);
    expect(day.className).toContain("bg-glint/11");
    expect(screen.getByText("Day 18.11.")).toBeTruthy();
    expect(within(grid).getAllByRole("gridcell").filter((each) => each.className.includes("bg-glint/11"))).toEqual([day]);
  });

  it("names Mondays under their own columns", () => {
    const { names } = show();
    expect(names()).toEqual(["2.11.", "9.11.", "16.11.", "23.11.", "Today"]);
    const monday = document.querySelector<HTMLElement>('figcaption [data-name^="2026-11-23"]')!;
    // 23 November is the 25th of the thirty days.
    expect(monday.style.gridColumnStart).toBe("25");
  });

  it("leaves out names that would touch", () => {
    // A week of columns is narrower than a name and the gap.
    const width = ((NAME_PX + AXIS_LABEL_GAP_PX - 1) / 7) * DAYS;
    const { names } = show(width);
    // Today leaves no room for the Monday before it, and every other one fits.
    expect(names()).toEqual(["2.11.", "16.11.", "Today"]);
  });

  it("opens a day with play", () => {
    const { grid, onOpenDay } = show();
    fireEvent.click(within(grid).getByRole("gridcell", { name: /^Day 19\.11\./ }));
    expect(onOpenDay).not.toHaveBeenCalled();
    fireEvent.click(within(grid).getByRole("gridcell", { name: /^Day 20\.11\./ }));
    expect(onOpenDay).toHaveBeenCalledWith(POINTS[21]);
    fireEvent.mouseMove(within(grid).getByRole("gridcell", { name: /^Day 20\.11\./ }));
    expect(screen.getByText("Click to open this day in the journal")).toBeTruthy();
  });

  it("opens cards by moves alone", () => {
    const { grid } = show();
    const day = (name: RegExp) => within(grid).getByRole("gridcell", { name });
    const card = () => document.querySelector("[data-layout-popup]")?.textContent ?? null;
    // The page scrolls the day under a pointer at rest.
    fireEvent.mouseEnter(day(/^Day 20\.11\./));
    expect(card()).toBeNull();
    fireEvent.mouseMove(day(/^Day 20\.11\./));
    expect(card()).toContain("Day 20.11.");
    // Escape keeps it away until the pointer comes to another day.
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.mouseMove(day(/^Day 20\.11\./));
    expect(card()).toBeNull();
    fireEvent.mouseMove(day(/^Day 19\.11\./));
    expect(card()).toContain("Day 19.11.");
    fireEvent.mouseLeave(grid);
    expect(card()).toBeNull();
  });

  it("keys move and Enter opens", () => {
    const { grid, onOpenDay } = show();
    fireEvent.keyDown(grid, { key: "End" });
    expect(grid.getAttribute("aria-activedescendant")).toBe(`play-bars-${POINTS[DAYS - 1].key}`);
    expect(screen.getByText("Enter opens this day in the journal")).toBeTruthy();
    fireEvent.keyDown(grid, { key: "ArrowLeft" });
    fireEvent.keyDown(grid, { key: "Enter" });
    expect(onOpenDay).not.toHaveBeenCalled();
    fireEvent.keyDown(grid, { key: "ArrowRight" });
    fireEvent.keyDown(grid, { key: "Enter" });
    expect(onOpenDay).toHaveBeenCalledWith(POINTS[DAYS - 1]);
  });
});
