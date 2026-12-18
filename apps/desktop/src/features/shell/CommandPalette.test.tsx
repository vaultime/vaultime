// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { entryId } from "@/features/journal/week";
import { HOUR_MS, PALETTE_NOTES_SEARCHING } from "@/lib/constants";
import { foldText } from "@/lib/search";
import { formatDate, parseVaultimeDate, toDayKey } from "@/lib/time";
import type { Game, Session, SessionList, SessionNote } from "@/lib/types";
import { failing, loadSampleData, openApp } from "@/test/app";

// Counts how often the palette folds a note.
vi.mock("@/lib/search", async (importOriginal) => {
  const search = await importOriginal<typeof import("@/lib/search")>();
  return { ...search, foldText: vi.fn(search.foldText) };
});

// Settings shows ignored programs only once there is one.
beforeAll(() => loadSampleData("?ignored=1"));

afterEach(() => failing.clear());

const ctrlK = () => fireEvent.keyDown(window, { key: "k", ctrlKey: true });
const field = () => screen.findByLabelText("Search games, notes, pages and actions");
const palette = () => screen.queryByRole("dialog", { name: "Command palette" });
const heading = (name: string, level = 1) => screen.findByRole("heading", { level, name }, { timeout: 8000 });

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
const internals = () => (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;

/** Opens the palette on Home. */
async function openPalette() {
  const app = openApp("/home");
  await screen.findByText("Active share", undefined, { timeout: 8000 });
  ctrlK();
  return app;
}

/** The note rows the open palette lists for `query`. */
async function noteRows(query: string) {
  fireEvent.change(await field(), { target: { value: query } });
  return within(screen.getByRole("listbox"))
    .queryAllByRole("option")
    .filter((option) => option.lastElementChild?.textContent === "Note");
}

/** A note on the session `id`, as the core lists it. */
const told = (id: string, note: string): SessionNote => ({ session_id: id, note, updated_at: "" });

/** Runs `test` while the core's answers go through `change`. */
async function changed(change: (cmd: string, answered: unknown) => unknown, test: () => Promise<void>) {
  const answer = internals().invoke;
  internals().invoke = async (cmd, args) => change(cmd, await answer(cmd, args));
  try {
    await test();
  } finally {
    internals().invoke = answer;
  }
}

/** Opens the palette and picks the command with `label`. */
async function pick(label: string) {
  ctrlK();
  fireEvent.change(await field(), { target: { value: label } });
  fireEvent.click(within(screen.getByRole("listbox")).getByText(label, { exact: true }));
  await waitFor(() => expect(palette()).toBeNull());
}

describe("the command palette", () => {
  it("scrolls the active option in", { timeout: 20_000 }, async () => {
    // The list shows only some options, so an arrow key may move past its edge.
    const scrolled = vi.spyOn(HTMLElement.prototype, "scrollIntoView");
    try {
      await openPalette();
      const search = await field();
      fireEvent.keyDown(search, { key: "ArrowUp" });
      const last = within(screen.getByRole("listbox")).getAllByRole("option").at(-1)!;
      expect(last.getAttribute("aria-selected")).toBe("true");
      expect(scrolled.mock.contexts.at(-1)).toBe(last);
      expect(scrolled.mock.lastCall?.[0]).toEqual({ block: "nearest" });
      fireEvent.keyDown(search, { key: "ArrowDown" });
      expect(scrolled.mock.contexts.at(-1)).toBe(within(screen.getByRole("listbox")).getAllByRole("option")[0]);
    } finally {
      scrolled.mockRestore();
    }
  });

  it("keeps its choice under a resting pointer", { timeout: 20_000 }, async () => {
    openApp("/library");
    await screen.findByRole("heading", { level: 1, name: "All games" }, { timeout: 8000 });
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const options = within(await screen.findByRole("listbox", { name: "Results" })).getAllByRole("option");
    // The list opens or scrolls under it.
    fireEvent.mouseEnter(options[2]);
    expect(options[0].getAttribute("aria-selected")).toBe("true");
    fireEvent.mouseMove(options[2]);
    expect(options[2].getAttribute("aria-selected")).toBe("true");
  });

  it("links settings to their sections", { timeout: 20_000 }, async () => {
    const { at } = openApp("/settings");
    await heading("Ignored programs", 2);
    ctrlK();
    const settings = within(await screen.findByRole("listbox"))
      .getAllByRole("option")
      .filter((option) => option.lastElementChild?.textContent === "Setting")
      .map((option) => option.querySelector("span > span")!.textContent!);
    expect(settings).toContain("This PC");
    fireEvent.keyDown(await field(), { key: "Escape" });

    for (const label of settings) {
      await pick(label);
      const anchor = at().split("#")[1];
      expect(document.getElementById(anchor), label).not.toBeNull();
    }
  });

  it("opens views as new pages", { timeout: 20_000 }, async () => {
    // The page itself and a dialog open in its place instead.
    const { at, navigate } = openApp("/home");
    act(() => navigate("/library"));
    await heading("All games");
    await pick("Favorites");
    expect(at()).toBe("/library?favorites=1");
    act(() => navigate(-1));
    await waitFor(() => expect(at()).toBe("/library"));
    await pick("All games");
    expect(at()).toBe("/library");

    await pick("Discover games");
    expect(at()).toBe("/library?discover=1");
    act(() => navigate(-1));
    await waitFor(() => expect(at()).toBe("/home"));
  });

  it("starts over when Ctrl+K closes it", { timeout: 20_000 }, async () => {
    openApp("/journal");
    await heading("This week");
    ctrlK();
    fireEvent.change(await field(), { target: { value: "eld" } });
    ctrlK();
    await waitFor(() => expect(palette()).toBeNull());
    ctrlK();
    expect(((await field()) as HTMLInputElement).value).toBe("");
  });

  it("stays open on failed action", { timeout: 20_000 }, async () => {
    // It shows why the action failed.
    openApp("/library/game-2");
    await heading("Recent sessions", 2);
    failing.add("update_game");
    ctrlK();
    fireEvent.change(await field(), { target: { value: "Hide" } });
    fireEvent.keyDown(await field(), { key: "Enter" });
    expect((await screen.findByRole("alert")).textContent).toMatch(/^That did not work\./);
    expect(palette()).not.toBeNull();
  });

  it("offers year story and picture", { timeout: 20_000 }, async () => {
    // The sample data holds a year with play.
    openApp("/home");
    await screen.findByText("Active share", undefined, { timeout: 8000 });
    ctrlK();
    fireEvent.change(await field(), { target: { value: "year" } });
    const rows = within(screen.getByRole("listbox")).getAllByRole("option").map((row) => row.textContent ?? "");
    expect(rows.join()).toMatch(/Year in games.*Share your year|Share your year.*Year in games/);
  });

  it("finds notes with their game", { timeout: 20_000 }, async () => {
    // The sample data holds two notes about lanterns.
    await openPalette();
    const rows = await noteRows("LANTERN quest");
    expect(rows).toHaveLength(1);
    expect([...rows[0].querySelectorAll("mark")].map((mark) => mark.textContent)).toEqual(["lantern", "quest"]);
    expect(rows[0].getAttribute("aria-label")).toMatch(
      /^Left off at the bridge in the marsh, the lantern quest is still open\., .+, \w{3}.* \d+.*, Note$/,
    );
  });

  it("opens the line of a note", { timeout: 20_000 }, async () => {
    const { sessions } = (await internals().invoke("list_sessions", { recentDays: 7 })) as SessionList;
    const notes = (await internals().invoke("list_session_notes")) as SessionNote[];
    const noted = notes.find((note) => note.note.startsWith("Left off at the bridge"))!;
    const session = sessions.find((each) => each.id === noted.session_id)!;
    await openPalette();
    const [row] = await noteRows("bridge marsh");
    fireEvent.click(row);
    await waitFor(() => expect(palette()).toBeNull());
    await waitFor(
      () => expect(document.activeElement?.id).toBe(entryId(session.id, toDayKey(parseVaultimeDate(session.started_at_wall)))),
      { timeout: 8000 },
    );
  });

  it("finds no note from one letter", { timeout: 20_000 }, async () => {
    await openPalette();
    expect(await noteRows("l")).toEqual([]);
    expect(await noteRows("l a")).toEqual([]);
    expect(await noteRows("la")).not.toEqual([]);
  });

  it("lists each line's note once", { timeout: 20_000 }, async () => {
    // A copy folded into a line carries the line's words, another one no line shows has its own.
    const { sessions } = (await internals().invoke("list_sessions", { recentDays: 7 })) as SessionList;
    const line = sessions.find((session) => session.game_id === "game-1" && session.ended_at_wall)!;
    const copy = { ...line, id: "read-again", counted_runtime_ms: 0, counts_as_play: false };
    const unshown = { ...copy, id: "read-unshown" };
    await changed(
      (cmd, answered) =>
        cmd === "list_session_notes"
          ? [told(line.id, "Twice told."), told(copy.id, "Twice told."), told(unshown.id, "Nowhere to open.")]
          : cmd === "list_sessions"
            ? {
                ...(answered as SessionList),
                sessions: [...(answered as SessionList).sessions, copy, unshown],
                copies: { [line.id]: [copy.id] },
                unshown_copies: [unshown.id],
              }
            : answered,
      async () => {
        await openPalette();
        expect(await noteRows("twice told")).toHaveLength(1);
        expect(await noteRows("nowhere")).toEqual([]);
      },
    );
  });

  it("leaves out notes of hidden games", { timeout: 20_000 }, async () => {
    // The note about the canyon belongs to the fifth game, which is then hidden.
    const { unmount } = await openPalette();
    expect(await noteRows("canyon")).toHaveLength(1);
    unmount();
    await changed(
      (cmd, answered) =>
        cmd === "list_games" ? (answered as Game[]).map((game) => ({ ...game, is_hidden: game.id === "game-5" })) : answered,
      async () => {
        await openPalette();
        expect(await noteRows("canyon")).toEqual([]);
      },
    );
  });

  it("dates copies by their line", { timeout: 20_000 }, async () => {
    // A copy folded into the newest line began before the line after it, as a read can past midnight.
    const { sessions } = (await internals().invoke("list_sessions", { recentDays: 7 })) as SessionList;
    const [line, next] = sessions
      .filter((session) => session.game_id === "game-1" && session.ended_at_wall)
      .sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
    const started = new Date(Date.parse(next.started_at_wall) - HOUR_MS).toISOString();
    const copy = { ...line, id: "read-again", started_at_wall: started, counted_runtime_ms: 0, counts_as_play: false };
    const day = (session: Session) =>
      formatDate(parseVaultimeDate(session.started_at_wall), { weekday: "short", day: "numeric", month: "short" });
    await changed(
      (cmd, answered) =>
        cmd === "list_session_notes"
          ? [told(copy.id, "Camp by the copy."), told(next.id, "Camp by the next.")]
          : cmd === "list_sessions"
            ? { ...(answered as SessionList), sessions: [...(answered as SessionList).sessions, copy], copies: { [line.id]: [copy.id] } }
            : answered,
      async () => {
        await openPalette();
        const rows = (await noteRows("camp")).map((row) => row.getAttribute("aria-label") ?? "");
        expect(rows).toHaveLength(2);
        expect(rows[0]).toMatch(/^Camp by the copy\./);
        expect(rows[0]).toContain(day(line));
        expect(rows[1]).toMatch(/^Camp by the next\./);
      },
    );
  });

  it("skips another game's copies", { timeout: 20_000 }, async () => {
    // One phone app can stand for two games, and its copy then folds into the other's line.
    const { sessions } = (await internals().invoke("list_sessions", { recentDays: 7 })) as SessionList;
    const line = sessions.find((session) => session.game_id === "game-1" && session.ended_at_wall)!;
    const copy = { ...line, id: "read-again", game_id: "game-2", counted_runtime_ms: 0, counts_as_play: false };
    await changed(
      (cmd, answered) =>
        cmd === "list_session_notes"
          ? [told(copy.id, "Camp of another game.")]
          : cmd === "list_sessions"
            ? { ...(answered as SessionList), sessions: [...(answered as SessionList).sessions, copy], copies: { [line.id]: [copy.id] } }
            : answered,
      async () => {
        await openPalette();
        expect(await noteRows("camp")).toEqual([]);
      },
    );
  });

  it("folds notes once per opening", { timeout: 20_000 }, async () => {
    // Keys only look through them.
    vi.mocked(foldText).mockClear();
    await openPalette();
    for (const query of ["la", "lan", "lantern"]) await noteRows(query);
    const folds = vi.mocked(foldText).mock.calls.length;
    expect(folds).toBeGreaterThan(0);
    fireEvent.keyDown(await field(), { key: "Escape" });
    await waitFor(() => expect(palette()).toBeNull());
    ctrlK();
    for (const query of ["ca", "canyon"]) await noteRows(query);
    expect(vi.mocked(foldText).mock.calls.length).toBe(2 * folds);
  });

  it("shows the newest notes only", { timeout: 20_000 }, async () => {
    // Every finished session of the first game has a note that matches.
    const { sessions } = (await internals().invoke("list_sessions", { recentDays: 7 })) as SessionList;
    const played = sessions
      .filter((session) => session.game_id === "game-1" && session.ended_at_wall)
      .sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
    await changed(
      (cmd, answered) =>
        cmd === "list_session_notes"
          ? played.map((session, index) => ({ session_id: session.id, note: `Camp ${index}`, updated_at: "" }))
          : answered,
      async () => {
        await openPalette();
        const rows = await noteRows("camp");
        expect(rows.map((row) => row.querySelector("mark")?.parentElement?.textContent)).toEqual(
          [...Array(PALETTE_NOTES_SEARCHING).keys()].map((index) => `Camp ${index}`),
        );
      },
    );
  });
});
