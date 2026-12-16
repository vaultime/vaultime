// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { failing, loadSampleData, openApp } from "@/test/app";

beforeAll(async () => {
  await loadSampleData();
});

afterEach(() => {
  failing.clear();
});

/** The titles of the games Home offers to pick up, in order. */
async function pickUp(): Promise<string[]> {
  const row = await screen.findByRole("region", { name: "Pick up where you left off" }, { timeout: 8000 });
  return within(row)
    .getAllByRole("link")
    .map((link) => document.getElementById(link.getAttribute("aria-labelledby") ?? "")?.textContent ?? "");
}

describe("Home", () => {
  it("offers games in progress first", { timeout: 20_000 }, async () => {
    // The sample data sets two games to Playing and one On hold, finishes one and drops one.
    openApp("/home");
    const titles = await pickUp();
    expect(new Set(titles.slice(0, 3))).toEqual(new Set(["Balatro", "Hollow Knight", "Stardew Valley"]));
    expect(titles).toContain("Celeste");
    expect(titles).not.toContain("Hades II");
    expect(titles).not.toContain("Outer Wilds");
    // Nor the stand-in of a game a backup lacked.
    expect(titles).not.toContain("Game not in the backup");
  });

  it("tells how a game was left", { timeout: 20_000 }, async () => {
    // The sample data leaves a note on the newest session of the fourth game, set to Playing and left alone.
    openApp("/home");
    await pickUp();
    const link = screen.getByRole("link", { name: "Hollow Knight" });
    const caption = document.getElementById(link.getAttribute("aria-describedby") ?? "")?.textContent;
    expect(caption).toMatch(/^Playing, Not played since .+“Left off at the bridge in the marsh, the lantern quest is still open\.”$/);
  });

  it("reads failed recent days again", { timeout: 20_000 }, async () => {
    failing.add("get_recent_play");
    openApp("/home");
    expect(await screen.findByText(/days could not be read/, undefined, { timeout: 8000 })).toBeTruthy();
    // No zeros stand in for play that could not be read.
    expect(screen.queryByText("Active share")).toBeNull();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Active share")).toBeTruthy();
  });
});
