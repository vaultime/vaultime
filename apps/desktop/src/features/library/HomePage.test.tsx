// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { failing, loadSampleData, openApp } from "@/test/app";

beforeAll(async () => {
  await loadSampleData();
});

afterEach(() => {
  failing.clear();
});

describe("Home", () => {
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
