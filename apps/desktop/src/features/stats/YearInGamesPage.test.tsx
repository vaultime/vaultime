// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { screen } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());

describe("Year in games", () => {
  it("leads back to Stats by name", { timeout: 20_000 }, async () => {
    openApp("/stats/year");
    expect(await screen.findByRole("link", { name: "Year in games, back to Stats" }, { timeout: 8000 })).toBeTruthy();
  });

  it("draws the logo in the accent", { timeout: 20_000 }, async () => {
    openApp("/stats/year");
    await screen.findByRole("heading", { level: 1, name: /^Your \d{4}$/ }, { timeout: 8000 });
    // The frame and the hands take the accent, the pivot the text color.
    const marks = [...document.querySelectorAll(".text-accent > svg")];
    expect(marks.length).toBeGreaterThan(0);
    for (const mark of marks) expect(mark.querySelector("circle.fill-text")).not.toBeNull();
  });
});
