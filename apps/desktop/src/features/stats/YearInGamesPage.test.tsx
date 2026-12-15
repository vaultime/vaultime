// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import type { YearPlay } from "@/lib/types";
import { failing, loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());
afterEach(() => failing.clear());

describe("Year in games", () => {
  it("leads back to Stats by name", { timeout: 20_000 }, async () => {
    openApp("/stats/year");
    expect(await screen.findByRole("link", { name: "Year in games, back to Stats" }, { timeout: 8000 })).toBeTruthy();
  });

  it("reads a failed year again", { timeout: 20_000 }, async () => {
    failing.add("get_year_play");
    openApp("/stats/year");
    expect(await screen.findByText("Your year did not load.", undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Next chapter" })).toBeTruthy();
  });

  it("says nearly all for nearly all", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    // All but half a minute through Steam, that half minute through GOG.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      const play = result as YearPlay;
      return {
        ...play,
        launchers: [
          { launcher: "steam", runtime_ms: play.played_ms - 30_000, games: [] },
          { launcher: "gog", runtime_ms: 30_000, games: [] },
        ],
      };
    };
    try {
      openApp("/stats/year");
      fireEvent.click(await screen.findByRole("button", { name: /Where your hours came from/ }, { timeout: 8000 }));
      expect(await screen.findByText("Nearly all of it through Steam.")).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("says the chapter a step shows", { timeout: 20_000 }, async () => {
    openApp("/stats/year");
    const next = await screen.findByRole("button", { name: "Next chapter" }, { timeout: 8000 });
    const chapters = within(screen.getByRole("list", { name: "Chapters" })).getAllByRole("button");
    fireEvent.click(next);
    // Each chapter's button starts with its number, as 02.
    const title = chapters[1].textContent!.replace(/^\d+/, "");
    const said = await screen.findByText(`${title}, chapter 2 of ${chapters.length}`);
    expect(said.getAttribute("role")).toBe("status");
  });

  it("reads the number it lands on", { timeout: 20_000 }, async () => {
    openApp("/stats/year");
    const card = await screen.findByRole("article", { name: /, chapter 1 of \d+$/ }, { timeout: 8000 });
    const final = [...card.querySelectorAll(".sr-only")].find((each) => each.getAttribute("role") !== "status");
    const counted = final?.previousElementSibling;
    expect(final?.textContent).toMatch(/\d/);
    expect(counted?.getAttribute("aria-hidden")).toBe("true");
    await waitFor(() => expect(counted?.textContent).toBe(final?.textContent));
  });

  it("draws the logo in the accent", { timeout: 20_000 }, async () => {
    openApp("/stats/year");
    await screen.findByRole("heading", { level: 1, name: /^Your \d{4}$/ }, { timeout: 8000 });
    // The frame and the hands take the accent, the pivot the text color.
    const marks = [...document.querySelectorAll(".text-accent > svg")];
    expect(marks.length).toBeGreaterThan(0);
    for (const mark of marks) expect(mark.querySelector("circle.fill-text")).not.toBeNull();
  });
});
