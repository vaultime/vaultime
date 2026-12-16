// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { SETTINGS_UNREAD } from "@/features/settings/settings-context";
import { ACTIVE_POLL_MS, HOUR_MS, LIVE_TOTALS_REFRESH_MS } from "@/lib/constants";
import { formatHoursMinutes } from "@/lib/time";
import type { ActiveSessions, Game, MonthPlay } from "@/lib/types";
import { failing, loadSampleData, openApp } from "@/test/app";
import { settle } from "@/test/waits";
import { entryId } from "./week";

// The third day of December, so the journal recaps November.
beforeAll(() => loadSampleData("?clock=2026-12-03T20-30"));

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
const internals = () => (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
// The answers before the test changed them, put back after each test.
let original: Invoke | null = null;
// How often the month was asked for and answered since the test changed the answers.
let reads = { asked: 0, answered: 0 };

/** Answers `cmd` with `change` made to its answer, and counts the reads of the month. */
function changeAnswer(cmd: string, change: (answer: unknown) => unknown) {
  original ??= internals().invoke;
  const before = internals().invoke;
  internals().invoke = async (asked, args) => {
    if (asked === "get_month_play" && cmd === "get_month_play") reads.asked += 1;
    const result = await before(asked, args);
    if (asked === "get_month_play" && cmd === "get_month_play") reads.answered += 1;
    return asked === cmd ? change(result) : result;
  };
}

/** Lets `get_month_play` answer with `change` made to its answer. */
const changeMonth = (change: (play: MonthPlay) => MonthPlay) =>
  changeAnswer("get_month_play", (play) => change(play as MonthPlay));

afterEach(async () => {
  vi.useRealTimers();
  failing.clear();
  if (original) internals().invoke = original;
  original = null;
  reads = { asked: 0, answered: 0 };
  await internals().invoke("set_setting", { key: "month_recap_put_away", value: "" });
});

const recap = () => screen.findByRole("region", { name: "Your November" }, { timeout: 8000 });

async function openJournal(path = "/journal") {
  const app = openApp(path);
  await screen.findByRole("heading", { level: 1, name: "This week" }, { timeout: 8000 });
  return app;
}

/** Opens the journal on `day` of December 2026, in the evening. */
async function openOnDay(day: number) {
  vi.useFakeTimers({ toFake: ["Date"], shouldAdvanceTime: true });
  vi.setSystemTime(new Date(2026, 11, day, 20, 30));
  changeMonth((play) => play);
  const app = await openJournal();
  // The week of the day drew, so the recap's month was read with it, or not asked for.
  await screen.findByRole("button", { name: "Previous week" });
  await settle();
  return app;
}

describe("the recap of a month", () => {
  it("tells last month on day 3", { timeout: 20_000 }, async () => {
    await openJournal();
    const panel = await recap();
    expect(within(panel).getByText("Days played")).toBeTruthy();
    // The sample data's newest game joined the journal in November.
    expect(within(panel).getByText("New in your journal")).toBeTruthy();
    expect(within(panel).getByRole("link", { name: "See November in Stats" }).getAttribute("href")).toBe(
      "/stats?month=2026-11",
    );
    expect(within(panel).getByRole("button", { name: "Put away your November" }).getAttribute("title")).toBe(
      "Put away your November. It stays in Stats.",
    );
    // The longest session, named as the stats page names it.
    const month = (await internals().invoke("get_month_play", { year: 2026, month: 11 })) as MonthPlay;
    const fact = within(panel).getByText("Longest session").parentElement!;
    expect(within(fact).getByText(formatHoursMinutes(month.play.longest_session!.counted_runtime_ms))).toBeTruthy();
    expect(within(panel).queryByText(/^The longest/)).toBeNull();
  });

  it("lists facts as terms", { timeout: 20_000 }, async () => {
    // Each fact holds only its title and its values, the covers in a value hidden from screen readers.
    await openJournal();
    const list = within(await recap()).getByText("Days played").closest("dl")!;
    for (const group of list.children) {
      const tags = [...group.children].map((part) => part.tagName);
      expect(tags[0]).toBe("DT");
      expect(tags.slice(1).every((tag) => tag === "DD")).toBe(true);
    }
    // The longest session shows the cover of its game.
    expect(list.querySelectorAll('dd[aria-hidden="true"]').length).toBeGreaterThan(0);
  });

  it("recaps on days 1 and 7", { timeout: 20_000 }, async () => {
    const { unmount } = await openOnDay(1);
    expect(await recap()).toBeTruthy();
    unmount();
    await openOnDay(7);
    expect(await recap()).toBeTruthy();
  });

  it("leaves day 8 alone", { timeout: 20_000 }, async () => {
    await openOnDay(8);
    expect(reads.asked).toBe(0);
    expect(screen.queryByRole("region", { name: "Your November" })).toBeNull();
  });

  it("lands jump with recap", { timeout: 20_000 }, async () => {
    // The month answers after the week would, yet the recap is in place when the
    // jump to a line of the 3rd scrolls, so the line never moves down.
    const line = entryId("session-4-1", "2026-12-03");
    const atScroll: boolean[] = [];
    const scrolled = vi.spyOn(HTMLElement.prototype, "scrollIntoView").mockImplementation(function (this: HTMLElement) {
      if (this.id === line) atScroll.push(screen.queryByRole("region", { name: "Your November" }) !== null);
    });
    changeAnswer("get_month_play", (play) => new Promise((resolve) => setTimeout(() => resolve(play), 300)));
    try {
      openApp("/journal?session=session-4-1");
      await waitFor(() => expect(document.activeElement?.id).toBe(line), { timeout: 8000 });
      expect(atScroll[0]).toBe(true);
    } finally {
      scrolled.mockRestore();
    }
  });

  it("reads again on new sessions", { timeout: 20_000 }, async () => {
    // A session that ends makes the core's revision move, and the journal reads the month again with the week.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    let moved = false;
    changeAnswer("get_active_sessions", (active) =>
      moved ? { ...(active as ActiveSessions), revision: (active as ActiveSessions).revision + 1 } : active,
    );
    changeMonth((play) => (moved ? { ...play, play: { ...play.play, played_ms: HOUR_MS - 1 } } : play));
    await openJournal();
    await recap();
    const before = reads.answered;
    moved = true;
    await act(() => vi.advanceTimersByTimeAsync(ACTIVE_POLL_MS));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Your November" })).toBeNull(), { timeout: 8000 });
    expect(reads.answered).toBeGreaterThan(before);
  });

  it("reads month once while playing", { timeout: 20_000 }, async () => {
    // A game runs, so the week is read again every minute, and the month only when the sessions change.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    changeMonth((play) => play);
    let weeks = 0;
    changeAnswer("get_journal_week", (week) => {
      weeks += 1;
      return week;
    });
    await openJournal();
    await recap();
    const [asked, read] = [reads.asked, weeks];
    await act(() => vi.advanceTimersByTimeAsync(LIVE_TOTALS_REFRESH_MS));
    await waitFor(() => expect(weeks).toBeGreaterThan(read));
    await settle();
    expect(reads.asked).toBe(asked);
    expect(screen.getByRole("region", { name: "Your November" })).toBeTruthy();
  });

  it("reads failed month again while playing", { timeout: 20_000 }, async () => {
    // The week's next read, a minute on, takes the month again without Try again.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    failing.add("get_month_play");
    await openJournal();
    expect(await screen.findByText(/^Your November could not be read: Get_month_play failed/)).toBeTruthy();
    failing.clear();
    await act(() => vi.advanceTimersByTimeAsync(LIVE_TOTALS_REFRESH_MS));
    expect(await recap()).toBeTruthy();
  });

  it("names no hidden games", { timeout: 20_000 }, async () => {
    // The game played most, the new ones and the one of the longest session are hidden.
    const month = (await internals().invoke("get_month_play", { year: 2026, month: 11 })) as MonthPlay;
    const hidden = new Set([
      month.play.split[0].game_id,
      ...month.new_games.map((game) => game.game_id),
      month.play.longest_session!.game_id,
    ]);
    changeAnswer("list_games", (games) =>
      (games as Game[]).map((game) => (hidden.has(game.id) ? { ...game, is_hidden: true } : game)),
    );
    await openJournal();
    const panel = await recap();
    expect(within(panel).queryByText("Longest session")).toBeNull();
    expect(within(panel).queryByText("New in your journal")).toBeNull();
    expect(within(panel).queryAllByRole("link").map((link) => link.getAttribute("href"))).toEqual(["/stats?month=2026-11"]);
    expect(within(panel).getByText("Days played")).toBeTruthy();
  });

  it("stays off paged weeks", { timeout: 20_000 }, async () => {
    await openJournal();
    await recap();
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    await screen.findByRole("heading", { level: 1, name: "Last week" });
    expect(screen.queryByRole("region", { name: "Your November" })).toBeNull();
  });

  it("stays put away that month", { timeout: 20_000 }, async () => {
    // The focus goes to the page's heading, and the recap stays away when the journal opens again.
    const { unmount } = await openJournal();
    fireEvent.click(within(await recap()).getByRole("button", { name: "Put away your November" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Your November" })).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1, name: "This week" })));
    unmount();
    changeMonth((play) => play);
    await openJournal();
    // The week drew, and a month put away is not even read.
    await screen.findByRole("button", { name: "Previous week" });
    await settle();
    expect(reads.asked).toBe(0);
    expect(screen.queryByRole("region", { name: "Your November" })).toBeNull();
  });

  it("returns for next month", { timeout: 20_000 }, async () => {
    // October's put away leaves November's recap.
    await internals().invoke("set_setting", { key: "month_recap_put_away", value: "2026-10" });
    await openJournal();
    expect(await recap()).toBeTruthy();
  });

  it("says why it stayed", { timeout: 20_000 }, async () => {
    failing.add("set_setting");
    await openJournal();
    fireEvent.click(within(await recap()).getByRole("button", { name: "Put away your November" }));
    expect(await screen.findByText(/^Vaultime could not put your November away: Set_setting failed/)).toBeTruthy();
    expect(screen.getByRole("region", { name: "Your November" })).toBeTruthy();
  });

  it("words unread settings once", { timeout: 20_000 }, async () => {
    // The settings did not read, so nothing saves, which the notice says once.
    failing.add("list_settings");
    await openJournal();
    fireEvent.click(within(await recap()).getByRole("button", { name: "Put away your November" }));
    expect(await screen.findByText(`Your November stays: ${SETTINGS_UNREAD}`)).toBeTruthy();
    expect(screen.queryByText(/could not put/)).toBeNull();
    expect(screen.getByRole("region", { name: "Your November" })).toBeTruthy();
  });

  it("tells why month read failed", { timeout: 20_000 }, async () => {
    // Try again reads it once more.
    failing.add("get_month_play");
    await openJournal();
    expect(await screen.findByText(/^Your November could not be read: Get_month_play failed/)).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await recap()).toBeTruthy();
  });

  it("skips a month under an hour", { timeout: 20_000 }, async () => {
    changeMonth((play) => ({ ...play, play: { ...play.play, played_ms: HOUR_MS - 1 } }));
    await openJournal();
    await waitFor(() => expect(reads.answered).toBeGreaterThan(0));
    await settle();
    expect(screen.queryByRole("region", { name: "Your November" })).toBeNull();
  });

  it("shows exactly one hour", { timeout: 20_000 }, async () => {
    changeMonth((play) => ({ ...play, play: { ...play.play, played_ms: HOUR_MS } }));
    await openJournal();
    expect(await recap()).toBeTruthy();
  });
});
