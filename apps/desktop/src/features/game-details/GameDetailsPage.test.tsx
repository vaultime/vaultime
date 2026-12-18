// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { STAND_IN_HINT } from "@/lib/game-metadata";
import type { Milestone, SessionList, SessionNote } from "@/lib/types";
import { failing, loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());
afterEach(() => failing.clear());

describe("a game's page", () => {
  it("reads a failed history again", { timeout: 20_000 }, async () => {
    failing.add("get_play_totals");
    openApp("/library/game-1");
    expect(await screen.findByText(/The history could not be read/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/The history could not be read/)).toBeNull());
  });

  it("reads a failed first play again", { timeout: 20_000 }, async () => {
    failing.add("get_first_play");
    openApp("/library/game-1");
    expect(await screen.findByText(/The history could not be read/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/The history could not be read/)).toBeNull());
  });

  it("reaches back to first play", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const firstYear = new Date((await answer("get_first_play", { gameId: "game-1" })) as string).getFullYear();
    // A clock set back while its first session ran placed play on the evening before its year.
    const earlier = new Date(firstYear - 1, 11, 31, 23, 40).toISOString();
    internals.invoke = (cmd, args) =>
      cmd === "get_first_play" && args?.gameId === "game-1" ? Promise.resolve(earlier) : answer(cmd, args);
    try {
      openApp("/library/game-1");
      fireEvent.click(await screen.findByRole("button", { name: "Years" }, { timeout: 8000 }));
      expect(await screen.findByRole("gridcell", { name: new RegExp(`^${firstYear - 1},`) })).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("keeps bars until next range", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    let answerMonths = () => {};
    internals.invoke = (cmd, args) =>
      cmd === "get_play_totals" && args?.bucket === "month"
        ? new Promise((resolve, reject) => {
            answerMonths = () => (failing.has(cmd) ? reject(new Error("held")) : resolve(answer(cmd, args)));
          })
        : answer(cmd, args);
    const bars = (name: RegExp) => screen.queryByRole("grid", { name });
    try {
      openApp("/library/game-1");
      await waitFor(() => expect(bars(/last thirty days/)).toBeTruthy(), { timeout: 8000 });
      fireEvent.click(screen.getByRole("button", { name: "12 months" }));
      expect(bars(/last thirty days/)).toBeTruthy();
      act(() => answerMonths());
      await waitFor(() => expect(bars(/last twelve months/)).toBeTruthy());
      expect(bars(/last thirty days/)).toBeNull();
      // A range that could not be read leaves no bars of another under its notice.
      fireEvent.click(screen.getByRole("button", { name: "30 days" }));
      await waitFor(() => expect(bars(/last thirty days/)).toBeTruthy());
      fireEvent.click(screen.getByRole("button", { name: "12 months" }));
      failing.add("get_play_totals");
      act(() => answerMonths());
      expect(await screen.findByText(/The history could not be read/)).toBeTruthy();
      expect(bars(/last thirty days/)).toBeNull();
    } finally {
      internals.invoke = answer;
    }
  });

  it("shows notes of folded copies", { timeout: 20_000 }, async () => {
    // The newest play of the game was read again, and the note was left on that read.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    internals.invoke = async (cmd, args) => {
      const answered = await answer(cmd, args);
      if (cmd === "list_session_notes") {
        return [...(answered as SessionNote[]), { session_id: "read-again", note: "Left on the copy.", updated_at: "" }];
      }
      if (cmd !== "list_sessions") return answered;
      const list = answered as SessionList;
      const line = list.sessions.find((session) => session.game_id === "game-2" && session.ended_at_wall)!;
      const copy = { ...line, id: "read-again", counted_runtime_ms: 0, counted_active_ms: 0, counted_idle_ms: 0, counts_as_play: false };
      return { ...list, sessions: [...list.sessions, copy], copies: { [line.id]: [copy.id] } };
    };
    try {
      openApp("/library/game-2");
      expect(await screen.findByText("“Left on the copy.”", undefined, { timeout: 8000 })).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("says a line corrects its copy", { timeout: 20_000 }, async () => {
    // The newest play of the game is the copy a correction wrote of its first read.
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    internals.invoke = async (cmd, args) => {
      const answered = await answer(cmd, args);
      if (cmd !== "list_sessions") return answered;
      const list = answered as SessionList;
      const line = list.sessions.find((session) => session.game_id === "game-2" && session.ended_at_wall)!;
      const first = { ...line, id: "first-read", counted_runtime_ms: 0, counted_active_ms: 0, counted_idle_ms: 0, counts_as_play: false };
      return { ...list, sessions: [...list.sessions, first], copies: { [line.id]: [first.id] }, corrects: { [line.id]: first.id } };
    };
    try {
      openApp("/library/game-2");
      expect(await screen.findByText("Corrected from the first read of this play, counted once.", undefined, { timeout: 8000 })).toBeTruthy();
    } finally {
      internals.invoke = answer;
    }
  });

  it("keeps totals its marks lack", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const first: Milestone = { game_id: "game-1", session_id: null, day: "2025-01-04", what: { kind: "first" } };
    const longest: Milestone = {
      game_id: "game-1",
      session_id: null,
      day: "2025-03-04",
      what: { kind: "longest_game", runtime_ms: 4 * 3_600_000, beaten_ms: 3 * 3_600_000 },
    };
    // The game's marks with only `kept` of those two.
    const showing = (kept: Milestone[]) => {
      internals.invoke = async (cmd, args) => {
        const list = (await answer(cmd, args)) as SessionList;
        if (cmd !== "list_sessions") return list;
        const marks = list.milestones["game-1"];
        const others = marks.reached.filter((mark) => mark.what.kind !== "first" && mark.what.kind !== "longest_game");
        return { ...list, milestones: { ...list.milestones, "game-1": { ...marks, reached: [...kept, ...others] } } };
      };
    };
    try {
      showing([]);
      const { unmount } = openApp("/library/game-1");
      const aside = await screen.findByRole("complementary", { name: "Details" }, { timeout: 8000 });
      expect(within(aside).getByText("First played")).toBeTruthy();
      expect(within(aside).getByText("Longest")).toBeTruthy();
      unmount();
      // Where the line of marks shows them, the totals leave them out.
      showing([first, longest]);
      openApp("/library/game-1");
      const again = await screen.findByRole("complementary", { name: "Details" }, { timeout: 8000 });
      await waitFor(() => expect(within(again).queryByText("First played")).toBeNull());
      expect(within(again).queryByText("Longest")).toBeNull();
    } finally {
      internals.invoke = answer;
    }
  });

  it("explains a stand-in", { timeout: 20_000 }, async () => {
    openApp("/library/stand-in");
    expect(await screen.findByText(STAND_IN_HINT, undefined, { timeout: 8000 })).toBeTruthy();
    // It says it is one where another game says where it came from.
    expect(screen.getByText("Stand-in").previousElementSibling?.textContent).toBe("/");
    expect(screen.getByText(/Came with the sessions of PC not in the backup/)).toBeTruthy();
    expect(screen.getByRole("button", { name: /^Counts as: / })).toBeTruthy();
    // It waits to be linked or removed, so no play is added to it.
    expect(screen.queryByRole("button", { name: /Add a session/ })).toBeNull();
  });

  it("reads why sessions are flagged again", { timeout: 20_000 }, async () => {
    failing.add("get_notable_events_for_game");
    openApp("/library/game-1");
    expect(await screen.findByText(/could not read why sessions of this game/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/could not read why sessions/)).toBeNull());
  });
});
