// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { HOUR_MS, MONTHS_PER_YEAR } from "@/lib/constants";
import { monthName } from "@/lib/month-recap";
import { tookPercent } from "@/lib/shares";
import { monthKey, monthStats } from "@/lib/stats";
import { formatDayAndMonth } from "@/lib/time";
import type { Game, MonthPlay, YearPlay } from "@/lib/types";
import { failing, loadSampleData, openApp } from "@/test/app";
import { settle } from "@/test/waits";

// A test page draws no card.
vi.mock("./share-card-draw", () => ({ drawShareCard: vi.fn(async () => {}) }));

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

/** The title of `month` of `year`, January as 0, as the Month view heads it today. */
function monthTitle(year: number, month: number): string {
  const now = new Date();
  const index = year * MONTHS_PER_YEAR + month;
  const current = now.getFullYear() * MONTHS_PER_YEAR + now.getMonth();
  if (index === current) return "This month";
  if (index === current - 1) return "Last month";
  return monthName(new Date(year, month, 1).getFullYear(), new Date(year, month, 1).getMonth(), now);
}

/** Answers `get_first_play` with the first of `month` of `year`, January as 0, for as long as `run` takes. */
async function firstPlayIn(year: number, month: number, run: () => Promise<void>) {
  type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
  const answer = internals.invoke;
  const first = new Date(year, month, 1, 20, 0).toISOString();
  internals.invoke = (cmd, args) => (cmd === "get_first_play" ? Promise.resolve(first) : answer(cmd, args));
  try {
    await run();
  } finally {
    internals.invoke = answer;
  }
}

describe("the month view", () => {
  it("opens from the address", { timeout: 20_000 }, async () => {
    // The sample data's last game came into the journal last month.
    const now = new Date();
    openApp(`/stats?month=${monthKey(now.getFullYear(), now.getMonth() - 1)}`);
    await heading("Last month");
    expect(screen.getByRole("button", { name: "Month" }).getAttribute("aria-pressed")).toBe("true");
    expect(await screen.findByRole("heading", { level: 2, name: "New in your journal" })).toBeTruthy();
    expect(screen.getByRole("grid", { name: /^Time played on every day of / })).toBeTruthy();
  });

  it("opens this month for others", { timeout: 20_000 }, async () => {
    // A year under 1000 names no month a date can hold.
    openApp("/stats?month=0099-05");
    await heading("This month");
    expect(screen.getByRole("button", { name: "Month" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("counts first month from start", { timeout: 20_000 }, async () => {
    // Vaultime began counting on the 3rd of last month.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const now = new Date();
    const began = new Date(now.getFullYear(), now.getMonth() - 1, 3);
    const key = monthKey(began.getFullYear(), began.getMonth());
    internals.invoke = async (cmd, args) => {
      const answered = await answer(cmd, args);
      return cmd === "get_month_play" ? { ...(answered as MonthPlay), began_on: `${key}-03` } : answered;
    };
    try {
      openApp(`/stats?month=${key}`);
      await heading("Last month");
      const days = new Date(began.getFullYear(), began.getMonth() + 1, 0).getDate() - 2;
      expect(await screen.findByText(`of ${days} days since ${formatDayAndMonth(began)}`)).toBeTruthy();
      // The days before it stay blank in the calendar, and only those after it open.
      const grid = screen.getByRole("grid", { name: /^Time played on every day of / });
      const open = within(grid)
        .getAllByRole("gridcell")
        .filter((day) => day.getAttribute("aria-disabled") !== "true");
      expect(open).toHaveLength(days);
    } finally {
      internals.invoke = answer;
    }
  });

  it("steps back to first month", { timeout: 20_000 }, async () => {
    const now = new Date();
    const first = new Date(now.getFullYear(), now.getMonth() - 2, 1);
    await firstPlayIn(first.getFullYear(), first.getMonth(), async () => {
      openApp("/stats");
      await heading("This year");
      fireEvent.click(screen.getByRole("button", { name: "Month" }));
      await heading("This month");
      const previous = () => screen.getByRole("button", { name: "Previous month" });
      expect(screen.getByRole("button", { name: "Next month" }).getAttribute("aria-disabled")).toBe("true");
      for (const title of ["Last month", monthTitle(first.getFullYear(), first.getMonth())]) {
        await waitFor(() => expect(previous().getAttribute("aria-disabled")).toBeNull());
        fireEvent.click(previous());
        await heading(title);
      }
      expect(previous().getAttribute("aria-disabled")).toBe("true");
    });
  });

  it("steps across a new year", { timeout: 20_000 }, async () => {
    const year = new Date().getFullYear();
    await firstPlayIn(year - 2, 0, async () => {
      openApp(`/stats?month=${year}-01`);
      await heading(monthTitle(year, 0));
      fireEvent.click(screen.getByRole("button", { name: "Previous month" }));
      await heading(monthTitle(year - 1, 11));
      expect(screen.getByText(`Stats, December ${year - 1}`)).toBeTruthy();
    });
  });

  it("opens month from year bars", { timeout: 20_000 }, async () => {
    // This month has play in the sample data, so its bar is a button that opens it.
    await openStats();
    const bar = within(screen.getByRole("list", { name: /^Active and idle time for each month of / })).getAllByRole(
      "listitem",
    )[new Date().getMonth()];
    const open = within(bar).getByRole("button", { name: /\. Enter opens this month$/ });
    open.focus();
    fireEvent.click(open);
    // The bar goes with the year, so the focus goes to the title, not to the page's body.
    const title = await heading("This month");
    await waitFor(() => expect(document.activeElement).toBe(title));
  });

  it("focuses no month left early", { timeout: 20_000 }, async () => {
    // The month is still read when the player goes back to the year, so it opens later from Month.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const waiting: (() => void)[] = [];
    internals.invoke = (cmd, args) =>
      cmd === "get_month_play"
        ? new Promise((resolve) => waiting.push(() => resolve(answer(cmd, args))))
        : answer(cmd, args);
    try {
      await openStats();
      const bar = within(screen.getByRole("list", { name: /^Active and idle time for each month of / })).getAllByRole(
        "listitem",
      )[new Date().getMonth()];
      fireEvent.click(within(bar).getByRole("button", { name: /\. Enter opens this month$/ }));
      await settle();
      fireEvent.click(screen.getByRole("button", { name: "Year" }));
      await settle();
      const month = screen.getByRole("button", { name: "Month" });
      month.focus();
      fireEvent.click(month);
      act(() => waiting.forEach((each) => each()));
      await heading("This month");
      await settle();
      expect(document.activeElement).toBe(month);
    } finally {
      internals.invoke = answer;
    }
  });

  it("shares the month", { timeout: 20_000 }, async () => {
    const now = new Date();
    const { at } = openApp(`/stats?month=${monthKey(now.getFullYear(), now.getMonth() - 1)}`);
    await heading("Last month");
    fireEvent.click(await screen.findByRole("button", { name: "Share your month" }));
    expect(await screen.findByRole("heading", { name: "Share your month" })).toBeTruthy();
    expect(at()).toBe("/stats?share=month");
    // The page under the dialog stays on the month.
    expect(screen.getByRole("heading", { level: 1, name: "Last month", hidden: true })).toBeTruthy();
  });

  it("shares only the read shown", { timeout: 20_000 }, async () => {
    // The month waits for its read, so the year's play is still on the page.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    let answerMonth = () => {};
    internals.invoke = (cmd, args) =>
      cmd === "get_month_play"
        ? new Promise((resolve) => (answerMonth = () => resolve(answer(cmd, args))))
        : answer(cmd, args);
    try {
      await openStats();
      expect(await screen.findByRole("button", { name: "Share your year" })).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Month" }));
      await settle();
      // The button stays in its place and waits for the month with its dialog.
      fireEvent.click(screen.getByRole("button", { name: "Share your month" }));
      await settle();
      expect(screen.queryByRole("dialog")).toBeNull();
      act(() => answerMonth());
      expect(await screen.findByRole("heading", { name: "Share your month" })).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("names a hidden top game", { timeout: 20_000 }, async () => {
    // Stats names hidden games everywhere, so the month's sentence names the one played most too.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const { invoke } = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const now = new Date();
    const last = new Date(now.getFullYear(), now.getMonth() - 1, 1);
    const played = (await invoke("get_month_play", { year: last.getFullYear(), month: last.getMonth() + 1 })) as MonthPlay;
    const [top] = monthStats(last.getFullYear(), last.getMonth(), played).split;
    const game = ((await invoke("list_games")) as Game[]).find((each) => each.id === top.gameId)!;
    await invoke("update_game", { id: game.id, input: { is_hidden: true } });
    try {
      openApp(`/stats?month=${monthKey(last.getFullYear(), last.getMonth())}`);
      const title = await heading("Last month");
      const sentence = title.closest("header")!.querySelector("p")!;
      expect(within(sentence).getByText(game.title, { selector: "em" })).toBeTruthy();
      expect(sentence.textContent).toContain(`${game.title} led with `);
    } finally {
      await invoke("update_game", { id: game.id, input: { is_hidden: false } });
    }
  });

  it("says nothing was played", { timeout: 20_000 }, async () => {
    // A month long before the sample data's first play.
    openApp("/stats?month=2020-01");
    await heading("January 2020");
    expect(await screen.findByText("Nothing played in January 2020.")).toBeTruthy();
    expect(screen.queryByText(/ in numbers$/)).toBeNull();
    expect(screen.getByRole("button", { name: "Previous month" }).getAttribute("aria-disabled")).toBe("true");
  });
});

describe("the stats page", () => {
  it("back returns to paged year", { timeout: 20_000 }, async () => {
    // The step button keeps the focus while the year is read.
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

  it("says the top game's part", { timeout: 20_000 }, async () => {
    await openStats();
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const { invoke } = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const play = (await invoke("get_year_play", { year: new Date().getFullYear() })) as YearPlay;
    const games = (await invoke("list_games")) as Game[];
    const [top] = play.split;
    const title = games.find((game) => game.id === top.game_id)?.title;
    // Its part of the active time, which the core ranks it by.
    const share = tookPercent(top.active_ms, play.active_ms);
    expect(await screen.findByText(`${title} took ${share} % of your active time.`)).toBeTruthy();
  });

  it("quotes the top game's active part", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    let title: string | undefined;
    // A game left open for 100 hours with 10 active, and one played 30 hours of its 32.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      const play = result as YearPlay;
      const [first, second] = play.split;
      const games = (await answer("list_games")) as Game[];
      title = games.find((game) => game.id === first.game_id)?.title;
      const part = (gameId: string, hours: number, active: number) => ({
        game_id: gameId,
        runtime_ms: hours * HOUR_MS,
        active_ms: active * HOUR_MS,
        idle_ms: (hours - active) * HOUR_MS,
      });
      const split = [part(first.game_id, 32, 30), part(second.game_id, 100, 10)];
      return {
        ...play,
        played_ms: 132 * HOUR_MS,
        active_ms: 40 * HOUR_MS,
        idle_ms: 92 * HOUR_MS,
        games: split,
        split,
        top_game: { game_id: first.game_id, hidden: false },
      };
    };
    try {
      await openStats();
      expect(await screen.findByText(`${title} took 75 % of your active time.`)).toBeTruthy();
      expect(screen.getByText(/ led with thirty hours of active play\.$/)).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("tells nothing under a minute", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    // Half a minute of play in one session.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      return { ...(result as YearPlay), played_ms: 30_000, active_ms: 30_000, idle_ms: 0, sessions_count: 1 };
    };
    try {
      await openStats();
      expect(await screen.findByText("Nothing played this year yet.")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Share your year" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Year in games" })).toBeNull();
      expect(screen.queryByText(/ in numbers$/)).toBeNull();
    } finally {
      internals.invoke = answer;
    }
  });

  it("capitalizes a removed game", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    // The game played most is no longer in the library.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      const play = result as YearPlay;
      const [top, ...rest] = play.split;
      return { ...play, split: [{ ...top, game_id: "removed" }, ...rest] };
    };
    try {
      await openStats();
      expect(await screen.findByText(/^A removed game took \d+ % of your active time\.$/)).toBeTruthy();
      // At the start of the sentence on top and as its row's label.
      expect(screen.getByText("A removed game", { selector: "em" })).toBeTruthy();
      expect(screen.getByText("A removed game", { selector: "ol li span" })).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("says all for one game", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    let title: string | undefined;
    // A year of one game.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      const play = result as YearPlay;
      const [top] = play.split;
      const games = (await answer("list_games")) as Game[];
      title = games.find((game) => game.id === top.game_id)?.title;
      return {
        ...play,
        games: play.games.filter((game) => game.game_id === top.game_id),
        split: [{ ...top, runtime_ms: play.played_ms }],
      };
    };
    try {
      await openStats();
      expect(await screen.findByText(`All of your playtime was in ${title}.`)).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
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

  it("reaches back to the first play", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const firstYear = new Date((await answer("get_first_play", { gameId: null })) as string).getFullYear();
    // A clock set back while the first session ran placed play on the evening before its year.
    const earlier = new Date(firstYear - 1, 11, 31, 23, 40).toISOString();
    internals.invoke = (cmd, args) => (cmd === "get_first_play" ? Promise.resolve(earlier) : answer(cmd, args));
    try {
      await openStats();
      const previous = () => screen.getByRole("button", { name: "Previous year" });
      for (let year = new Date().getFullYear(); year >= firstYear; year--) {
        await waitFor(() => expect(previous().getAttribute("aria-disabled")).toBeNull());
        fireEvent.click(previous());
      }
      await heading(firstYear === new Date().getFullYear() ? "Last year" : String(firstYear - 1));
      expect(previous().getAttribute("aria-disabled")).toBe("true");
    } finally {
      internals.invoke = answer;
    }
  });

  it("reads a failed first play again", { timeout: 20_000 }, async () => {
    failing.add("get_first_play");
    await openStats();
    expect(await screen.findByText(/How far back your play goes could not be read/)).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/How far back your play goes/)).toBeNull());
  });

  it("heads an unreadable view", { timeout: 20_000 }, async () => {
    // Its steps stay, so the player can move on from it.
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

  it("leaves out games without a part", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    // A game that only sat idle beside one played has no part of the time.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      const play = result as { split: object[] };
      const [first, ...rest] = play.split;
      const idle = { game_id: "idle-beside", runtime_ms: 0, active_ms: 0, idle_ms: 0 };
      return { ...play, split: [first, idle, ...rest] };
    };
    try {
      await openStats();
      await screen.findByText(/took \d+ % of your active time\.$/);
      expect(screen.queryByText("a removed game")).toBeNull();
    } finally {
      internals.invoke = answer;
    }
  });

  it("keeps bars in their rows", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    // The game played most was active longer, the second ran twice as long.
    internals.invoke = async (cmd, args) => {
      const result = await answer(cmd, args);
      if (cmd !== "get_year_play") return result;
      const play = result as { split: object[] };
      const [first, second, ...rest] = play.split;
      const part = (minutes: number, active: number) => ({
        runtime_ms: minutes * 60_000,
        active_ms: active * 60_000,
        idle_ms: (minutes - active) * 60_000,
      });
      return { ...play, split: [{ ...first, ...part(60, 50) }, { ...second, ...part(120, 40) }, ...rest] };
    };
    try {
      await openStats();
      await screen.findByText(/took \d+ % of your active time\.$/);
      const widths = [...document.querySelectorAll<HTMLElement>("ol li [title$=' idle']")].map((bar) =>
        Number.parseFloat(bar.style.width),
      );
      expect(widths.length).toBeGreaterThan(1);
      expect(Math.max(...widths)).toBe(100);
    } finally {
      internals.invoke = answer;
    }
  });
});
