// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { COMPACT_QUERY } from "@/lib/window-class";
import { loadSampleData, openApp } from "@/test/app";
import { commandHeld, historyStepOf, placeOf, stepOf } from "./shortcuts";

beforeAll(() => loadSampleData());

afterEach(() => vi.restoreAllMocks());

/** A window of the compact class, which the document here never is by its size. */
function compactWindow() {
  const matchMedia = window.matchMedia.bind(window);
  vi.spyOn(window, "matchMedia").mockImplementation((query) => matchMedia(query === COMPACT_QUERY ? "(min-width: 0px)" : query));
}

const key = (init: KeyboardEventInit, target: Element = document.body) => fireEvent.keyDown(target, init);
const ctrl = (name: string, target?: Element) => key({ key: name, ctrlKey: true }, target);
const heading = (name: string) => screen.findByRole("heading", { level: 1, name }, { timeout: 8000 });

describe("the keys of the app", () => {
  it("read AltGr brackets and digits", () => {
    // Digits count where they sit, and other modifiers leave a key unread.
    const press = (init: KeyboardEventInit & { altGraph?: boolean }) => {
      const event = new KeyboardEvent("keydown", init);
      event.getModifierState = (state: string) => state === "AltGraph" && Boolean(init.altGraph);
      return event;
    };
    expect(stepOf(press({ key: "[", ctrlKey: true, altKey: true, altGraph: true }))).toBe(-1);
    expect(stepOf(press({ key: "ArrowRight" }))).toBe(1);
    expect(stepOf(press({ key: "ArrowLeft", altKey: true }))).toBe(0);
    expect(stepOf(press({ key: "]", ctrlKey: true }))).toBe(0);
    // Command and a bracket go back and on in a Mac's browser history.
    expect(stepOf(press({ key: "[", metaKey: true }))).toBe(0);
    // German and Nordic Macs type the brackets with Option.
    expect(stepOf(press({ key: "[", altKey: true }))).toBe(-1);
    expect(stepOf(press({ key: "]", altKey: true }))).toBe(1);
    // Shift and an arrow select, and a held key steps only once.
    expect(stepOf(press({ key: "ArrowLeft", shiftKey: true }))).toBe(0);
    expect(stepOf(press({ key: "ArrowRight", ctrlKey: true, altKey: true, altGraph: true }))).toBe(0);
    expect(stepOf(press({ key: "ArrowRight", repeat: true }))).toBe(0);
    expect(stepOf(press({ key: "]", repeat: true }))).toBe(0);
    expect(placeOf(press({ key: "&", code: "Digit1", ctrlKey: true }))).toBe("page-home");
    expect(placeOf(press({ key: ",", metaKey: true }))).toBe("page-settings");
    expect(placeOf(press({ key: "2", ctrlKey: true, shiftKey: true }))).toBeNull();
    expect(placeOf(press({ key: "5", code: "Digit5", ctrlKey: true }))).toBeNull();
  });

  it("take only Command on Mac", () => {
    // On a Mac, Control and a letter edit text.
    const press = (init: KeyboardEventInit) => new KeyboardEvent("keydown", init);
    expect(commandHeld(press({ key: "k", metaKey: true }), true)).toBe(true);
    expect(commandHeld(press({ key: "k", ctrlKey: true }), true)).toBe(false);
    // Control and Command and F put a window in full screen.
    expect(commandHeld(press({ key: "f", ctrlKey: true, metaKey: true }), true)).toBe(false);
    expect(commandHeld(press({ key: "k", ctrlKey: true }), false)).toBe(true);
    expect(commandHeld(press({ key: "k", metaKey: true }), false)).toBe(true);
  });

  it("step history with Command brackets", () => {
    // The keys step only on a Mac.
    const press = (init: KeyboardEventInit) => new KeyboardEvent("keydown", init);
    expect(historyStepOf(press({ key: "[", metaKey: true }), true)).toBe(-1);
    expect(historyStepOf(press({ key: "]", metaKey: true }), true)).toBe(1);
    // German and Nordic Macs type the brackets with Option.
    expect(historyStepOf(press({ key: "[", metaKey: true, altKey: true }), true)).toBe(-1);
    expect(historyStepOf(press({ key: "]", metaKey: true, repeat: true }), true)).toBe(0);
    expect(historyStepOf(press({ key: "[", ctrlKey: true }), true)).toBe(0);
    expect(historyStepOf(press({ key: "k", metaKey: true }), true)).toBe(0);
    // Elsewhere the browser's own keys go back.
    expect(historyStepOf(press({ key: "[", metaKey: true }), false)).toBe(0);
  });

  it("open places outside fields", { timeout: 20_000 }, async () => {
    // Neither a field nor the palette lets the keys open a place.
    const { at } = openApp("/home");
    await screen.findByText("Active share", undefined, { timeout: 8000 });
    ctrl("2");
    await heading("This week");
    ctrl("3");
    await heading("This year");
    ctrl("4");
    await screen.findByLabelText("Find a game", undefined, { timeout: 8000 });
    expect(at()).toBe("/library");
    ctrl(",");
    await waitFor(() => expect(at()).toBe("/settings"));
    ctrl("1");
    await waitFor(() => expect(at()).toBe("/home"));

    ctrl("4");
    ctrl("2", await screen.findByLabelText("Find a game", undefined, { timeout: 8000 }));
    expect(at()).toBe("/library");
    ctrl("k");
    const search = await screen.findByLabelText("Search games, notes, pages and actions");
    ctrl("1", search);
    key({ key: "[" }, search);
    expect(at()).toBe("/library");
    const journal = within(screen.getByRole("listbox")).getByText("Journal", { exact: true }).closest("li")!;
    expect(journal.textContent).toContain("Ctrl 2");
  });

  it("step the journal by weeks", { timeout: 20_000 }, async () => {
    // A field keeps the keys for itself.
    openApp("/journal");
    await heading("This week");
    key({ key: "[" });
    await heading("Last week");
    // Held down, the key steps no further.
    key({ key: "[", repeat: true });
    key({ key: "ArrowLeft", shiftKey: true });
    key({ key: "ArrowRight" });
    await heading("This week");
    key({ key: "]" });
    key({ key: "[" }, document.querySelector('input[type="date"]')!);
    await heading("This week");
  });

  it("step the stats by years", { timeout: 20_000 }, async () => {
    openApp("/stats");
    await heading("This year");
    key({ key: "ArrowLeft" });
    await heading("Last year");
    key({ key: "]" });
    await heading("This year");
  });

  it("leave compact search its keys", { timeout: 20_000 }, async () => {
    compactWindow();
    const { at } = openApp("/journal");
    await heading("This week");
    fireEvent.click(screen.getByRole("button", { name: "Search games, notes and pages" }));
    const search = await screen.findByLabelText("Search games, notes, pages and actions");
    ctrl("3", search);
    key({ key: "[" }, search);
    key({ key: "ArrowLeft" }, search);
    expect(at()).toBe("/journal");
    fireEvent.keyDown(search, { key: "Escape" });
    await heading("This week");
  });

  it("open tab pages like tabs", { timeout: 20_000 }, async () => {
    // In the compact shell the key replaces the page as its tab does.
    compactWindow();
    const { at, navigate } = openApp("/journal");
    await heading("This week");
    ctrl("3");
    await heading("This year");
    // In place of the journal, as the tab opens it, so back leaves the stats where they are.
    act(() => navigate(-1));
    await heading("This year");
    expect(at()).toBe("/stats");
  });

  it("list shortcuts in a sheet", { timeout: 20_000 }, async () => {
    // The sheet leaves no step behind in the history.
    const { at } = openApp("/stats");
    await heading("This year");
    key({ key: "/", ctrlKey: true, shiftKey: true });
    const sheet = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    expect(at()).toBe("/stats?shortcuts=1");
    // The search and the find work from fields and dialogs too.
    expect(sheet.textContent).toContain("All but Ctrl K and Ctrl F wait while a field, menu or dialog has the focus.");
    expect(within(sheet).getByText("Journal").nextElementSibling?.textContent).toBe("Ctrl 2");
    expect(within(sheet).getByText("Settings").nextElementSibling?.textContent).toBe("Ctrl ,");
    // Only a Mac gets keys for back and forward from Vaultime itself.
    expect(within(sheet).queryByText("Back")).toBeNull();
    fireEvent.keyDown(sheet, { key: "Escape" });
    await waitFor(() => expect(at()).toBe("/stats"));
  });
});
