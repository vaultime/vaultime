// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());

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
  it("keeps the week paged to when back returns to it", { timeout: 20_000 }, async () => {
    const navigate = await openJournal();
    const previous = screen.getByRole("button", { name: "Previous week" });
    fireEvent.click(previous);
    fireEvent.click(previous);
    const paged = (await heading(/^Week of /)).textContent;

    act(() => navigate("/library/game-2"));
    await heading("Recent sessions", 2);
    act(() => navigate(-1));
    expect((await heading(/^Week of /)).textContent).toBe(paged);
  });
});
