// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { failing, loadSampleData, openApp } from "@/test/app";

// Settings shows ignored programs only once there is one.
beforeAll(() => loadSampleData("?ignored=1"));

afterEach(() => failing.clear());

const ctrlK = () => fireEvent.keyDown(window, { key: "k", ctrlKey: true });
const field = () => screen.findByLabelText("Search games, pages and actions");
const palette = () => screen.queryByRole("dialog", { name: "Command palette" });
const heading = (name: string, level = 1) => screen.findByRole("heading", { level, name }, { timeout: 8000 });

/** Opens the palette and picks the command with `label`. */
async function pick(label: string) {
  ctrlK();
  fireEvent.change(await field(), { target: { value: label } });
  fireEvent.click(within(screen.getByRole("listbox")).getByText(label, { exact: true }));
  await waitFor(() => expect(palette()).toBeNull());
}

describe("the command palette", () => {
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
});
