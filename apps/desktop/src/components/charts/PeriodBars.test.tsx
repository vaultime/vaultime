// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { HOUR_MS, PERIOD_MIN_PLAYED_MS, SECOND_MS } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { PeriodBars, type PeriodColumn } from "./PeriodBars";

const NONE: BucketPlay = { runtimeMs: 0, activeMs: 0, idleMs: 0, games: [] };
const PLAYED: BucketPlay = {
  runtimeMs: 2 * HOUR_MS,
  activeMs: 2 * HOUR_MS,
  idleMs: 0,
  games: [{ gameId: "a", runtimeMs: 2 * HOUR_MS, activeMs: 2 * HOUR_MS, idleMs: 0 }],
};
const COLUMNS: PeriodColumn[] = [
  { short: "Oct", long: "October 2026", play: PLAYED },
  { short: "Nov", long: "November 2026", play: NONE },
];
const HINTS = { click: "Click to open this month", key: "Enter opens this month" };

/** The bars of two months, the second without play, or of `columns`. */
function show(onOpen?: (index: number) => void, columns = COLUMNS) {
  render(
    <PeriodBars
      columns={columns}
      label="Active and idle time for each month of 2026"
      labelOf={() => ({ title: "Game", color: "red" })}
      onOpen={onOpen}
      openHints={HINTS}
    />,
  );
  return screen.getAllByRole("listitem");
}

describe("the period bars", () => {
  it("open a column with play", () => {
    // A button, which a click, Enter and Space press.
    const onOpen = vi.fn();
    const [october] = show(onOpen);
    const button = within(october).getByRole("button");
    fireEvent.click(button);
    expect(onOpen.mock.calls).toEqual([[0]]);
    expect(button.getAttribute("aria-label")).toMatch(/\. Enter opens this month$/);
  });

  it("open nothing without play", () => {
    const onOpen = vi.fn();
    const [, november] = show(onOpen);
    expect(within(november).queryByRole("button")).toBeNull();
    fireEvent.click(november);
    fireEvent.keyDown(november, { key: "Enter" });
    expect(onOpen).not.toHaveBeenCalled();
    expect(november.getAttribute("aria-label")).toBe("November 2026, not played");
  });

  it("open from a minute played", () => {
    // Less reads as nothing played in the month it would open.
    const played = (ms: number): BucketPlay => ({ runtimeMs: ms, activeMs: ms, idleMs: 0, games: [] });
    const [short, minute] = show(vi.fn(), [
      { short: "Oct", long: "October 2026", play: played(PERIOD_MIN_PLAYED_MS - SECOND_MS) },
      { short: "Nov", long: "November 2026", play: played(PERIOD_MIN_PLAYED_MS) },
    ]);
    expect(within(short).queryByRole("button")).toBeNull();
    expect(within(minute).getByRole("button")).toBeTruthy();
  });

  it("say what a click does", () => {
    const [october] = show(vi.fn());
    fireEvent.mouseEnter(within(october).getByRole("button"));
    expect(screen.getByText(HINTS.click)).toBeTruthy();
  });

  it("stay closed without a handler", () => {
    const [october] = show();
    fireEvent.mouseEnter(october);
    expect(screen.queryByText(HINTS.click)).toBeNull();
    expect(october.getAttribute("aria-label")).not.toMatch(/Enter/);
  });
});
