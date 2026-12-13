// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { FirstPlay } from "./FirstPlay";

vi.mock("@/lib/platform", async (original) => {
  const actual = await original<{ CAN: typeof Can }>();
  return {
    ...actual,
    PHONE: true,
    DEVICE: "device",
    ANY_DEVICE: "device",
    CAN: { ...actual.CAN, useFiles: false, trackLive: false },
  };
});

function show(hasGames: boolean) {
  render(
    <MemoryRouter>
      <FirstPlay shape="week" title="Your first session starts the journal" hasGames={hasGames}>
        Each session you play becomes a sentence here.
      </FirstPlay>
    </MemoryRouter>,
  );
  return screen.getByRole("region", { name: "Your first session starts the journal" });
}

describe("the first look on a phone", () => {
  it("says usage history counts games", () => {
    // The phone picked its games, and it offers Discover games, not Add a game.
    const first = show(true);
    expect(first.textContent).toContain("Vaultime counts your games from the usage history of this device.");
    expect(first.textContent).not.toContain("the clock starts");
    expect(within(first).getByRole("button", { name: "Discover games" })).toBeDefined();
    expect(within(first).queryByRole("button", { name: "Add a game" })).toBeNull();
  });

  it("asks to find games first", () => {
    // The phone has no games yet.
    expect(show(false).textContent).toContain("Find your games first");
  });
});
