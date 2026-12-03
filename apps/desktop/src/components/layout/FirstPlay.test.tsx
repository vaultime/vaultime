// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

// A fresh install: no games and nothing played.
beforeAll(() => loadSampleData("?mock=empty"));

const heading = (name: string) => screen.findByRole("heading", { level: 1, name }, { timeout: 8000 });

describe("a fresh install", () => {
  it("says what fills the journal and offers to discover games", { timeout: 20_000 }, async () => {
    const { at } = openApp("/journal");
    await heading("This week");
    const first = screen.getByRole("region", { name: "Your first session starts the journal" });
    expect(first.textContent).toContain("Find your games first");
    fireEvent.click(within(first).getByRole("button", { name: "Discover games" }));
    await waitFor(() => expect(at()).toBe("/library?discover=1"));
  });

  it("says what fills the stats and leaves out the story and the picture of a year without play", { timeout: 20_000 }, async () => {
    openApp("/stats");
    await heading("This year");
    expect(screen.getByRole("region", { name: "Your year fills in as you play" })).toBeDefined();
    expect(screen.queryByRole("link", { name: "Year in games" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Share your year" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "All time" }));
    expect(await screen.findByRole("heading", { level: 1, name: "All time" })).toBeDefined();
    expect(screen.getByRole("region", { name: "Your year fills in as you play" })).toBeDefined();
  });

  it("lets go of a share of the palette for a year without play", { timeout: 20_000 }, async () => {
    const { at } = openApp("/stats?share=1");
    await heading("This year");
    await waitFor(() => expect(at()).toBe("/stats"));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
