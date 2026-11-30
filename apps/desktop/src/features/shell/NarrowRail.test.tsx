// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";
import { CloudSessionContext, type CloudSessionContextValue } from "@/features/cloud/cloud-context";
import { NarrowRail } from "./NarrowRail";

function showAt(path: string, cloud: boolean) {
  render(
    <MemoryRouter initialEntries={[path]}>
      <CloudSessionContext.Provider value={{ enabled: cloud } as CloudSessionContextValue}>
        <NarrowRail />
      </CloudSessionContext.Provider>
    </MemoryRouter>,
  );
  return screen.getByRole("navigation", { name: "Main" });
}

describe("the narrow rail", () => {
  it("lists the places of the tabs and lights the one a page belongs to", () => {
    const rail = showAt("/library/game-2", false);
    const links = within(rail).getAllByRole("link");
    expect(links.map((link) => link.textContent || link.getAttribute("aria-label"))).toEqual([
      "Home",
      "Journal",
      "Stats",
      "Library",
      "Settings",
    ]);
    expect(within(rail).getByRole("link", { name: "Library" }).getAttribute("aria-current")).toBe("page");
    expect(within(rail).getByRole("link", { name: "Home" }).getAttribute("aria-current")).toBeNull();
  });

  it("shows Cloud at its foot while cloud backup is on", () => {
    const rail = showAt("/home", true);
    expect(within(rail).getByRole("link", { name: /Cloud/ })).toBeDefined();
  });
});
