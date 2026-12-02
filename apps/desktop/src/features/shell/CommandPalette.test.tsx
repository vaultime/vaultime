// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());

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
  it("opens a view of the page in front as a new page and a dialog in its place", { timeout: 20_000 }, async () => {
    const { at, navigate } = openApp("/home");
    act(() => navigate("/library"));
    await heading("All games");
    await pick("Favorites");
    expect(at()).toBe("/library?favorites=1");
    act(() => navigate(-1));
    await waitFor(() => expect(at()).toBe("/library"));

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
});
