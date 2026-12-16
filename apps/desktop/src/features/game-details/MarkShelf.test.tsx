// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { HOUR_MS, MINUTE_MS } from "@/lib/constants";
import type { GameMilestones, Milestone } from "@/lib/types";
import { MarkShelf } from "./MarkShelf";

const mark = (day: string | null, what: Milestone["what"], sessionId: string | null = "s"): Milestone => ({
  game_id: "game",
  session_id: sessionId,
  day,
  what,
});

const marks: GameMilestones = {
  reached: [
    mark(null, { kind: "hours", hours: 10 }, null),
    mark("2026-03-02", { kind: "back", away_since: "2025-12-01T20:00:00.000Z" }),
    mark("2026-03-10", { kind: "longest_game", runtime_ms: 3 * HOUR_MS, beaten_ms: HOUR_MS }),
    mark("2026-04-01", { kind: "longest_year", runtime_ms: 4 * HOUR_MS, year: 2026 }),
    mark("2026-05-20", { kind: "longest_game", runtime_ms: 4 * HOUR_MS + 21 * MINUTE_MS, beaten_ms: 3 * HOUR_MS }),
    mark("2026-07-14", { kind: "hours", hours: 25 }),
    mark("2026-09-01", { kind: "finished", played_ms: 183 * HOUR_MS }, null),
  ],
  next: { hours: 50, from_hours: 25, left_ms: 91 * HOUR_MS + 13 * MINUTE_MS },
};

function shelf(of: GameMilestones = marks) {
  return render(
    <MemoryRouter>
      <MarkShelf marks={of} color="red" />
    </MemoryRouter>,
  );
}

/** Each stop's words, past its seal, a drawing screen readers skip. */
const stops = () =>
  within(screen.getByRole("list"))
    .getAllByRole("listitem")
    .map((item) => [...item.querySelectorAll("a > span, div > span")].map((words) => words.textContent).join(" "));

describe("the shelf of marks", () => {
  it("lines up marks, next last", () => {
    shelf();
    const all = stops();
    expect(all[0]).toMatch(/^10 hours/);
    expect(all.at(-1)).toBe("Next, 50 hours 91h 13m away");
    expect(all.at(-2)).toMatch(/^Finished/);
  });

  it("shows the standing record only", () => {
    // The year's record belongs to the journal, and of the game's only the last stands.
    shelf();
    const longest = stops().filter((each) => each?.startsWith("Longest session"));
    expect(longest).toHaveLength(1);
    expect(longest[0]).toContain("4h 21m");
  });

  it("links each day", () => {
    shelf();
    const links = screen.getAllByRole("link");
    expect(links.map((link) => link.getAttribute("href"))).toEqual([
      "/journal?day=2026-03-02",
      "/journal?day=2026-05-20",
      "/journal?day=2026-07-14",
      "/journal?day=2026-09-01",
    ]);
  });

  it("names stops by their words", () => {
    shelf();
    expect(screen.getByRole("link", { name: /^Back after three months/ })).toBeTruthy();
    expect(screen.getByRole("link", { name: /^Finished 183h/ })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Marks" })).toBeTruthy();
  });

  it("keeps earlier marks apart", () => {
    // Two marks from before Vaultime have neither a session nor a day.
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    shelf({ ...marks, reached: [mark(null, { kind: "hours", hours: 10 }, null), mark(null, { kind: "hours", hours: 25 }, null)] });
    expect(stops().slice(0, 2)).toEqual(["10 hours Before Vaultime", "25 hours Before Vaultime"]);
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });

  it("measures again only on new shape", () => {
    // While the game runs, the way to the next mark counts down every minute, in figures of one width.
    const widths = vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(80);
    const later = (leftMs: number) => (
      <MemoryRouter>
        <MarkShelf marks={{ ...marks, next: { ...marks.next, left_ms: leftMs } }} color="red" />
      </MemoryRouter>
    );
    const { rerender } = shelf();
    const measured = widths.mock.calls.length;
    expect(measured).toBeGreaterThan(0);
    rerender(later(marks.next.left_ms - MINUTE_MS));
    rerender(later(marks.next.left_ms - 2 * MINUTE_MS));
    expect(widths).toHaveBeenCalledTimes(measured);
    // Fewer figures change the shape.
    rerender(later(9 * HOUR_MS));
    expect(widths.mock.calls.length).toBeGreaterThan(measured);
    widths.mockRestore();
  });

  it("shows the next mark alone", () => {
    shelf({ reached: [], next: { hours: 10, from_hours: 0, left_ms: 6 * HOUR_MS } });
    expect(stops()).toEqual(["Next, 10 hours 6h 00m away"]);
  });
});
