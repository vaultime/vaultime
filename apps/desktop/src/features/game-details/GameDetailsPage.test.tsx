// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { failing, loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());
afterEach(() => failing.clear());

describe("a game's page", () => {
  it("reads a failed history again", { timeout: 20_000 }, async () => {
    failing.add("get_play_totals");
    openApp("/library/game-1");
    expect(await screen.findByText(/The history could not be read/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/The history could not be read/)).toBeNull());
  });

  it("reads why sessions are flagged again", { timeout: 20_000 }, async () => {
    failing.add("get_notable_events_for_game");
    openApp("/library/game-1");
    expect(await screen.findByText(/could not read why sessions of this game/, undefined, { timeout: 8000 })).toBeTruthy();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/could not read why sessions/)).toBeNull());
  });
});
