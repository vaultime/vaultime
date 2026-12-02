// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { failing, loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());

afterEach(() => failing.clear());

const heading = (name: string | RegExp, level = 1) =>
  screen.findByRole("heading", { level, name }, { timeout: 8000 });

/** The journal opened from Home, at a place of the history of its own. */
async function openJournal() {
  const { navigate } = openApp("/home");
  act(() => navigate("/journal"));
  await heading("This week");
  return navigate;
}

describe("the journal", () => {
  it("keeps the week paged to and the step's focus, and back returns to it", { timeout: 20_000 }, async () => {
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

  it("keeps the header and its steps when a week cannot be read", { timeout: 20_000 }, async () => {
    await openJournal();
    failing.add("get_journal_week");
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    expect(await screen.findByText(/The week could not be read/)).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1, name: "This week" })).toBeTruthy();

    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Previous week" }));
    await heading(/^Week of /);
    expect(screen.queryByText(/could not be read/)).toBeNull();
  });
});
