// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { failing, loadSampleData, openApp } from "@/test/app";
import { settle } from "@/test/waits";

beforeAll(() => loadSampleData());

afterEach(() => failing.clear());

const heading = (name: string | RegExp, level = 1) =>
  screen.findByRole("heading", { level, name }, { timeout: 8000 });

/** Stats opened from Home, at a place of the history of its own. */
async function openStats() {
  const { navigate } = openApp("/home");
  act(() => navigate("/stats"));
  await heading("This year");
  return navigate;
}

describe("the stats page", () => {
  it("keeps the step's focus while a year is read, and back returns to the year", { timeout: 20_000 }, async () => {
    const navigate = await openStats();
    const previous = screen.getByRole("button", { name: "Previous year" });
    previous.focus();
    fireEvent.click(previous);
    expect(screen.getByRole("button", { name: "Previous year" })).toBe(previous);
    await heading("Last year");
    expect(document.activeElement).toBe(previous);

    act(() => navigate("/library/game-2"));
    await heading("Recent sessions", 2);
    act(() => navigate(-1));
    await heading("Last year");
  });

  it("says how long the top game ran", { timeout: 20_000 }, async () => {
    await openStats();
    // Each game's share counts the time it ran, which games side by side share.
    expect(await screen.findByText(/^.+ ran for \d+ % of your playtime\.$/)).toBeTruthy();
  });

  it("ignores a late year", { timeout: 20_000 }, async () => {
    await openStats();
    // Holds back the answer for the year stepped to first.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    let release: (() => void) | null = null;
    internals.invoke = (cmd, args) => {
      if (cmd !== "get_year_play" || release) return answer(cmd, args);
      return new Promise((resolve) => (release = () => resolve(answer(cmd, args))));
    };
    try {
      fireEvent.click(screen.getByRole("button", { name: "Previous year" }));
      fireEvent.click(await screen.findByRole("button", { name: "Next year" }));
      await heading("This year");
      await settle();
      const shown = document.querySelector("main")?.textContent;
      await act(async () => release?.());
      expect(screen.getByRole("heading", { level: 1, name: "This year" })).toBeTruthy();
      expect(document.querySelector("main")?.textContent).toBe(shown);
    } finally {
      internals.invoke = answer;
    }
  });

  it("reads a failed first year again", { timeout: 20_000 }, async () => {
    const { navigate } = openApp("/home");
    failing.add("get_year_play");
    act(() => navigate("/stats"));
    expect(await screen.findByText(/The year could not be read/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await heading("This year");
  });

  it("heads a view that cannot be read and keeps its steps", { timeout: 20_000 }, async () => {
    await openStats();
    failing.add("get_all_time_play");
    fireEvent.click(screen.getByRole("button", { name: "All time" }));
    expect(await screen.findByText(/Your play could not be read/)).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1, name: "All time" })).toBeTruthy();

    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Year" }));
    expect(screen.getByRole("button", { name: "Previous year" })).toBeTruthy();
    await waitFor(() => expect(screen.queryByText(/could not be read/)).toBeNull());
  });
});
