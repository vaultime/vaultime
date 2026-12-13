// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { CompactFrame } from "@/test/compact-frame";
import { press, pressButton, where } from "@/test/compact-steps";

// The demo on the website, whose router keeps its history to itself.
vi.mock("@/lib/demo", () => ({ DEMO: true }));

function open() {
  render(
    <MemoryRouter initialEntries={["/home"]}>
      <CompactFrame />
    </MemoryRouter>,
  );
}

describe("the compact shell of the demo", () => {
  it("goes back with Up", () => {
    open();
    press("Open a game");
    pressButton("Up");
    expect(where()).toBe("/home at 0");
  });

  it("goes back with Home tab", () => {
    // The tab returns to the place Home was left at.
    open();
    press("Library");
    press("Open a game");
    expect(where()).toBe("/library/game-2 at 2");
    press("Home");
    expect(where()).toBe("/home at 0");
  });
});
