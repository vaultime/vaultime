// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { LibraryHero } from "./LibraryHero";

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

describe("the top of Home on a phone whose games wait for their first session", () => {
  it("counts games from usage history", () => {
    // A phone sees no game run, so the hero says nothing of watching.
    // The title fits itself once the fonts are in, which happy-dom has none of.
    Object.defineProperty(document, "fonts", { value: { ready: Promise.resolve() }, configurable: true });
    render(
      <MemoryRouter>
        <LibraryHero kind="unplayed" gameCount={4} onDiscover={() => {}} onAdd={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.getByText("Counting four games")).toBeTruthy();
    expect(screen.getByText("Vaultime counts your games from the usage history of this device.")).toBeTruthy();
    expect(document.body.textContent).not.toContain("the clock starts");
    expect(document.body.textContent).not.toContain("Watching");
    expect(screen.queryByRole("button", { name: "Add a game" })).toBeNull();
  });
});
