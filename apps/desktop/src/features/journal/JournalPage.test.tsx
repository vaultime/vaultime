// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { DAY_MS } from "@/lib/constants";
import { parseVaultimeDate, toDayKey } from "@/lib/time";
import type { JournalWeekPlay, Session, SessionList, SessionScreenshots } from "@/lib/types";
import { PAGE_ID } from "@/lib/anchors";
import { failing, loadSampleData, openApp } from "@/test/app";
import { settle } from "@/test/waits";
import { entryId } from "./week";

beforeAll(() => loadSampleData());

afterEach(() => failing.clear());

const heading = (name: string | RegExp | ((accessibleName: string) => boolean), level = 1) =>
  screen.findByRole("heading", { level, name }, { timeout: 8000 });

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
const internals = () => (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;

/** A finished line of play that began three weeks ago or more, with the day it stands under. */
async function oldLine(): Promise<{ session: Session; day: string }> {
  const { sessions } = (await internals().invoke("list_sessions", { recentDays: 7 })) as SessionList;
  const session = sessions.find(
    (each) => each.ended_at_wall && each.counts_as_play && Date.now() - Date.parse(each.started_at_wall) > 21 * DAY_MS,
  )!;
  return { session, day: toDayKey(parseVaultimeDate(session.started_at_wall)) };
}

/** Waits for the focus on the entry of `sessionId` on `day`, where a jump leaves it. */
const focusedOn = (sessionId: string, day: string) =>
  waitFor(() => expect(document.activeElement?.id).toBe(entryId(sessionId, day)), { timeout: 8000 });

/** The journal opened from Home, at a place of the history of its own. */
async function openJournal() {
  const { navigate } = openApp("/home");
  act(() => navigate("/journal"));
  await heading("This week");
  return navigate;
}

describe("the journal", () => {
  it("back returns to paged week", { timeout: 20_000 }, async () => {
    // The step button keeps the focus while the weeks page.
    const navigate = await openJournal();
    const previous = screen.getByRole("button", { name: "Previous week" });
    previous.focus();
    fireEvent.click(previous);
    fireEvent.click(previous);
    const paged = (await heading(/^Week of /)).textContent;
    expect(document.activeElement).toBe(previous);

    act(() => navigate("/library/game-2"));
    await heading("Recent sessions", 2);
    act(() => navigate(-1));
    expect((await heading(/^Week of /)).textContent).toBe(paged);
  });

  it("goes to whole typed days", { timeout: 20_000 }, async () => {
    // A partly typed year stays put, with the focus back on its button.
    await openJournal();
    fireEvent.click(screen.getByRole("button", { name: "Go to a day" }));
    const field = screen.getAllByLabelText("Go to a day").find((element) => element.tagName === "INPUT")!;
    // The year field holds its first digit, which makes it year 2.
    fireEvent.change(field, { target: { value: "0002-03-14" } });
    fireEvent.keyDown(field, { key: "Enter" });
    // A jump would let the step forward go at once.
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Go to a day" }));
    expect(screen.getByRole("button", { name: "Next week" }).getAttribute("aria-disabled")).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Go to a day" }));
    const lastWeek = new Date();
    lastWeek.setDate(lastWeek.getDate() - 7);
    fireEvent.change(field, { target: { value: toDayKey(lastWeek) } });
    fireEvent.blur(field);
    await heading("Last week");
  });

  it("heads an unreadable week", { timeout: 20_000 }, async () => {
    // The week steps still lead on from it.
    await openJournal();
    failing.add("get_journal_week");
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    expect(await screen.findByText(/The week could not be read/)).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1, name: "Last week" })).toBeTruthy();

    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    await heading(/^Week of /);
    expect(screen.queryByText(/could not be read/)).toBeNull();
  });

  it("ignores a late week", { timeout: 20_000 }, async () => {
    await openJournal();
    // Holds back the answer for the week paged to first.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    let release: (() => void) | null = null;
    internals.invoke = (cmd, args) => {
      if (cmd !== "get_journal_week" || release) return answer(cmd, args);
      return new Promise((resolve) => (release = () => resolve(answer(cmd, args))));
    };
    try {
      fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
      fireEvent.click(await screen.findByRole("button", { name: "Next week" }));
      await heading("This week");
      await settle();
      const shown = document.querySelector("main")?.textContent;
      await act(async () => release?.());
      expect(screen.getByRole("heading", { level: 1, name: "This week" })).toBeTruthy();
      expect(document.querySelector("main")?.textContent).toBe(shown);
    } finally {
      internals.invoke = answer;
    }
  });

  it("draws lines from week rows", { timeout: 20_000 }, async () => {
    // The week counts a session other than the library does, as when a
    // write landed between the two reads.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const weeks: (string | undefined)[] = [];
    internals.invoke = async (cmd, args) => {
      const answered = await answer(cmd, args);
      if (cmd !== "get_journal_week") return answered;
      const week = answered as JournalWeekPlay;
      // One that ended, as a running one takes its times from the live bar's poll.
      const lines = new Set(week.days.flatMap((day) => day.session_ids));
      const first = week.sessions.find((session) => session.ended_at_wall && lines.has(session.id))?.id;
      weeks.push(first);
      return {
        ...week,
        sessions: week.sessions.map((session) =>
          session.id === first
            ? { ...session, counted_runtime_ms: 83 * 60_000, counted_active_ms: 83 * 60_000, counted_idle_ms: 0 }
            : session,
        ),
      };
    };
    try {
      await openJournal();
      await waitFor(() => expect(weeks.length).toBeGreaterThan(0));
      // Early in a week the sample sessions of this one may still run.
      if (!weeks.some(Boolean)) fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
      expect(await screen.findByText(/^1h 23m, all of it active/)).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("reads a failed first week again", { timeout: 20_000 }, async () => {
    const { navigate } = openApp("/home");
    failing.add("get_journal_week");
    act(() => navigate("/journal"));
    expect(await screen.findByText(/The week could not be read/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await heading("This week");
  });

  it("refuses an unreachable typed day", { timeout: 20_000 }, async () => {
    await openJournal();
    fireEvent.click(screen.getByRole("button", { name: "Go to a day" }));
    const field = screen.getAllByLabelText("Go to a day").find((element) => element.tagName === "INPUT")!;
    fireEvent.change(field, { target: { value: "0002-03-14" } });
    fireEvent.blur(field);
    expect(screen.getByRole("alert").textContent).toMatch(/^Pick a day from .+ up to today\.$/);
    expect(screen.getByRole("heading", { level: 1, name: "This week" })).toBeTruthy();
    // It belongs to the day typed, so another week leaves it behind.
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    await heading("Last week");
    expect(screen.queryByText(/^Pick a day from/)).toBeNull();
    // Nor does it come back with the week it was typed on.
    fireEvent.click(screen.getByRole("button", { name: "Next week" }));
    await heading("This week");
    expect(screen.queryByText(/^Pick a day from/)).toBeNull();
  });

  it("says why flags did not read", { timeout: 20_000 }, async () => {
    failing.add("get_notable_events_for_sessions");
    await openJournal();
    expect(await screen.findByText(/could not read why sessions of this week are flagged/)).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/could not read why/)).toBeNull());
  });

  it("reads only week session events", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>, ...rest: unknown[]) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const weeks: JournalWeekPlay[] = [];
    const asked: string[][] = [];
    let wholeGames = 0;
    internals.invoke = (cmd, args, ...rest) => {
      const answered = answer(cmd, args, ...rest);
      if (cmd === "get_journal_week") void Promise.resolve(answered).then((week) => weeks.push(week as JournalWeekPlay));
      if (cmd === "get_notable_events_for_sessions") asked.push(args?.sessionIds as string[]);
      if (cmd === "get_notable_events_for_game") wholeGames += 1;
      return answered;
    };
    try {
      await openJournal();
      await waitFor(() => expect(asked).not.toEqual([]));
      const week = new Set(
        weeks.at(-1)!.days.flatMap((day) => [...day.session_ids, ...day.parts.map((part) => part.session_id)]),
      );
      expect(week.size).toBeGreaterThan(0);
      expect(new Set(asked.at(-1))).toEqual(week);
      expect(wholeGames).toBe(0);
    } finally {
      internals.invoke = answer;
    }
  });

  it("opens the week of a line", { timeout: 20_000 }, async () => {
    const { session, day } = await oldLine();
    openApp(`/journal?session=${session.id}`);
    await heading(/^Week of /);
    await focusedOn(session.id, day);
  });

  it("goes to a line when open", { timeout: 20_000 }, async () => {
    // The journal came back by back first. Back then returns to the week
    // paged to from the line's, not to the line again.
    const { session, day } = await oldLine();
    const navigate = await openJournal();
    act(() => navigate("/library/game-2"));
    await heading("Recent sessions", 2);
    act(() => navigate(-1));
    await heading("This week");
    act(() => navigate(`/journal?session=${session.id}`));
    const week = (await heading(/^Week of /)).textContent;
    await focusedOn(session.id, day);
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    const paged = (await heading((name) => name.startsWith("Week of ") && name !== week)).textContent;
    act(() => navigate("/library/game-2"));
    await heading("Recent sessions", 2);
    act(() => navigate(-1));
    expect((await heading(/^Week of /)).textContent).toBe(paged);
  });

  it("lands a copy on its line", { timeout: 20_000 }, async () => {
    // A copy of the line's play that counts nothing, which has no line of its
    // own, read as beginning the week before, as one can past a Monday midnight.
    const { session: line, day } = await oldLine();
    const copy: Session = {
      ...line,
      id: "read-again",
      started_at_wall: new Date(Date.parse(line.started_at_wall) - 7 * DAY_MS).toISOString(),
      counted_runtime_ms: 0,
      counts_as_play: false,
    };
    const answer = internals().invoke;
    internals().invoke = async (cmd, args) => {
      const answered = await answer(cmd, args);
      if (cmd === "list_sessions") {
        const list = answered as SessionList;
        return { ...list, sessions: [...list.sessions, copy], copies: { [line.id]: [copy.id] } };
      }
      if (cmd !== "get_journal_week") return answered;
      const week = answered as JournalWeekPlay;
      if (!week.sessions.some((each) => each.id === line.id)) return week;
      return { ...week, sessions: [...week.sessions, copy], copies: { [line.id]: [copy.id] } };
    };
    try {
      openApp(`/journal?session=${copy.id}`);
      await heading(/^Week of /);
      await focusedOn(line.id, day);
    } finally {
      internals().invoke = answer;
    }
  });

  it("holds jump while strips load", { timeout: 20_000 }, async () => {
    // Screenshots of a session above the line come in after the jump and grow the day they sit in.
    const { session, day } = await oldLine();
    const resized: (() => void)[] = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        private readonly report: () => void;
        constructor(report: () => void) {
          this.report = report;
        }
        observe() {
          resized.push(this.report);
        }
        disconnect() {
          resized.splice(0, resized.length);
        }
      },
    );
    const scrolled = vi.spyOn(HTMLElement.prototype, "scrollIntoView");
    let answerShots: (found: SessionScreenshots[]) => void = () => {};
    const answer = internals().invoke;
    internals().invoke = async (cmd, args) => {
      if (cmd !== "session_screenshots") return answer(cmd, args);
      const [first] = args?.sessionIds as string[];
      const shot = { app_id: "1", file: "a.jpg", taken_at_ms: 0, width: 16, height: 9, thumbnail: null };
      return new Promise((resolve) => (answerShots = () => resolve([{ session_id: first, total: 1, shots: [shot] }])));
    };
    try {
      openApp(`/journal?session=${session.id}`);
      await focusedOn(session.id, day);
      const target = document.getElementById(entryId(session.id, day))!;
      const onTarget = () => scrolled.mock.contexts.filter((element) => element === target).length;
      expect(onTarget()).toBe(1);
      act(() => answerShots([]));
      await screen.findByRole("list", { name: "Screenshots from this session" });
      act(() => resized.forEach((report) => report()));
      expect(onTarget()).toBeGreaterThan(1);
      expect(scrolled.mock.lastCall?.[0]).toMatchObject({ block: "center" });
      // Once the player scrolls, the page stays where they took it.
      const held = onTarget();
      fireEvent.wheel(document.getElementById(PAGE_ID)!);
      act(() => resized.forEach((report) => report()));
      expect(onTarget()).toBe(held);
    } finally {
      internals().invoke = answer;
      scrolled.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("restores week of kept place", { timeout: 20_000 }, async () => {
    // The page stays open while the history steps back to an earlier place.
    const navigate = await openJournal();
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    await heading("Last week");
    act(() => navigate("/journal?again=1"));
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    await heading(/^Week of /);
    act(() => navigate(-1));
    await heading("Last week");
  });
});
