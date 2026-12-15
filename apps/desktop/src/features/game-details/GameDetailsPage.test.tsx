// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { STAND_IN_HINT } from "@/lib/game-metadata";
import type { SessionList, SessionNote } from "@/lib/types";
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
