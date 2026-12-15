// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { OPEN_SETTINGS_EVENT } from "@/lib/constants";
import { loadSampleData, openApp } from "@/test/app";

const events = new Map<string, () => void>();

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  MAC: true,
  shortcutLabel: (key: string) => `⌘${key}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  }),
}));

beforeAll(() => loadSampleData());

const command = (key: string, target: Element = document.body) => fireEvent.keyDown(target, { key, metaKey: true });
const heading = (name: string) => screen.findByRole("heading", { level: 1, name }, { timeout: 8000 });

/** Picks Settings in the menu of the app, once the page listens for it. */
async function pickSettings() {
  await waitFor(() => expect(events.has(OPEN_SETTINGS_EVENT)).toBe(true));
  act(() => events.get(OPEN_SETTINGS_EVENT)?.());
}

describe("the keys and the menu of a Mac", () => {
  it("step history with Command brackets", { timeout: 20_000 }, async () => {
    // A field keeps the key for itself.
    const { at, navigate } = openApp("/home");
    await screen.findByText("Active share", undefined, { timeout: 8000 });
    // The router tells where it is after the page drew, so each step waits for it.
    navigate("/stats");
    await heading("This year");
    await waitFor(() => expect(at()).toBe("/stats"));
    command("[");
    await waitFor(() => expect(at()).toBe("/home"));
    command("]");
    await waitFor(() => expect(at()).toBe("/stats"));

    navigate("/library");
    const field = await screen.findByLabelText("Find a game", undefined, { timeout: 8000 });
    await waitFor(() => expect(at()).toBe("/library"));
    command("[", field);
    // The field kept the key, so back from the page leads to Stats, not to Home.
    command("[");
    await waitFor(() => expect(at()).toBe("/stats"));
  });

  it("list back and forward", { timeout: 20_000 }, async () => {
    openApp("/stats");
    await heading("This year");
    command("/");
    const sheet = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    expect(within(sheet).getByText("Back").nextElementSibling?.textContent).toBe("⌘[");
    expect(within(sheet).getByText("Forward").nextElementSibling?.textContent).toBe("⌘]");
  });

  it("open Settings from app menu", { timeout: 20_000 }, async () => {
    // Also while the palette is open, which then closes.
    const { at } = openApp("/home");
    await screen.findByText("Active share", undefined, { timeout: 8000 });
    command("k");
    await screen.findByLabelText("Search games, notes, pages and actions");
    await pickSettings();
    await waitFor(() => expect(at()).toBe("/settings"));
    await waitFor(() => expect(screen.queryByLabelText("Search games, notes, pages and actions")).toBeNull());
  });

  it("leave another dialog open", { timeout: 20_000 }, async () => {
    // Settings was picked from the menu, also with the palette over the dialog.
    const { at } = openApp("/stats");
    await heading("This year");
    command("/");
    const sheet = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    expect(sheet.textContent).toContain(
      "All but ⌘K, ⌘F and ⌘, wait while a field, menu or dialog has the focus, and ⌘, waits only for a dialog other than the search.",
    );
    await pickSettings();
    expect(at()).toBe("/stats?shortcuts=1");

    command("k");
    await screen.findByLabelText("Search games, notes, pages and actions");
    await pickSettings();
    expect(at()).toBe("/stats?shortcuts=1");
    // Under the palette, which hides it from the reader of the screen.
    expect(screen.getByRole("dialog", { name: "Keyboard shortcuts", hidden: true })).toBeDefined();
    expect(screen.getByLabelText("Search games, notes, pages and actions")).toBeDefined();
  });
});
