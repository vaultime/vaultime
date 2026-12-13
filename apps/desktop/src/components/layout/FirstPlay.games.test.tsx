// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

// Games found or added, none of them played yet.
beforeAll(() => loadSampleData("?mock=unplayed"));

const heading = (name: string) => screen.findByRole("heading", { level: 1, name }, { timeout: 8000 });

describe("a library whose games wait for their first session", () => {
  it("says starting game is enough", { timeout: 20_000 }, async () => {
    // Home, the journal and the stats each say it.
    const { at, navigate } = openApp("/home");
    const hero = (await heading("Nothing played yet")).closest("section");
    expect(hero?.textContent).toContain("Watching");
    expect(hero?.textContent).toContain("Start a game of your library however you usually do, and the clock starts on its own.");

    navigate("/journal");
    await heading("This week");
    const journal = screen.getByRole("region", { name: "Your first session starts the journal" });
    expect(journal.textContent).toContain("Start a game of your library however you usually do, and the clock starts on its own.");
    expect(journal.textContent).not.toContain("Find your games first");

    navigate("/stats");
    await heading("This year");
    const stats = screen.getByRole("region", { name: "Your year fills in as you play" });
    expect(stats.textContent).toContain("the clock starts on its own");
    fireEvent.click(within(stats).getByRole("button", { name: "Add a game" }));
    await waitFor(() => expect(at()).toBe("/library?add=1"));
  });
});
