// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { HEATMAP_MONTHS_BELOW_PX } from "@/lib/constants";
import { formatDate, weekdayOf } from "@/lib/time";
import { loadSampleData, openApp } from "@/test/app";
import { FirstPlay } from "./FirstPlay";

// A fresh install: no games and nothing played.
beforeAll(() => loadSampleData("?mock=empty"));

afterEach(() => vi.restoreAllMocks());

const heading = (name: string) => screen.findByRole("heading", { level: 1, name }, { timeout: 8000 });

describe("a fresh install", () => {
  it("journal offers to discover games", { timeout: 20_000 }, async () => {
    // It also says what fills the journal.
    const { at } = openApp("/journal");
    await heading("This week");
    const first = screen.getByRole("region", { name: "Your first session starts the journal" });
    expect(first.textContent).toContain("Find your games first");
    fireEvent.click(within(first).getByRole("button", { name: "Discover games" }));
    await waitFor(() => expect(at()).toBe("/library?discover=1"));
  });

  it("stats leave out year story", { timeout: 20_000 }, async () => {
    // Without play they say what fills them and offer no picture to share.
    openApp("/stats");
    await heading("This year");
    expect(screen.getByRole("region", { name: "Your year fills in as you play" })).toBeDefined();
    expect(screen.queryByRole("link", { name: "Year in games" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Share your year" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "All time" }));
    expect(await screen.findByRole("heading", { level: 1, name: "All time" })).toBeDefined();
    expect(screen.getByRole("region", { name: "Your year fills in as you play" })).toBeDefined();
  });

  it("draws empty year by width", () => {
    // Month calendars in a narrow box, a row of weeks in a wide one.
    const year = new Date().getFullYear();
    const february = formatDate(new Date(year, 1, 1), { month: "short" });
    const empty = (width: number) => {
      vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(width);
      return render(
        <MemoryRouter>
          <FirstPlay shape="year" title="The year" hasGames={false}>
            Play fills it.
          </FirstPlay>
        </MemoryRouter>,
      );
    };

    const narrow = empty(HEATMAP_MONTHS_BELOW_PX - 1);
    // February under its weekdays, each of its days once.
    const days = screen.getByText(february).nextElementSibling!.children;
    expect(days).toHaveLength(weekdayOf(new Date(year, 1, 1)) + new Date(year, 2, 0).getDate());
    narrow.unmount();

    empty(HEATMAP_MONTHS_BELOW_PX);
    expect(screen.queryByText(february)).toBeNull();
    expect(screen.getAllByText(formatDate(new Date(year, 1, 1), { month: "narrow" })).length).toBeGreaterThan(0);
  });

  it("palette leaves out year story", { timeout: 20_000 }, async () => {
    // The picture of the year stays out too.
    openApp("/journal");
    await heading("This week");
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const search = await screen.findByLabelText("Search games, notes, pages and actions");
    fireEvent.change(search, { target: { value: "year" } });
    const rows = within(screen.getByRole("listbox"))
      .queryAllByRole("option")
      .map((row) => row.textContent ?? "");
    expect(rows.join()).toContain("Stats");
    expect(rows.join()).not.toMatch(/Year in games|Share your year/);
  });

  it("drops palette share without play", { timeout: 20_000 }, async () => {
    // A share link as the palette opens it shows no dialog and leaves the address.
    const { at } = openApp("/stats?share=1");
    await heading("This year");
    await waitFor(() => expect(at()).toBe("/stats"));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
