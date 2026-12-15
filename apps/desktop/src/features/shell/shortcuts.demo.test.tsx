// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { createEvent, fireEvent, screen, within } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { loadSampleData, openApp } from "@/test/app";

// The demo on the website, which leaves Ctrl and the digits to the browser's tabs.
vi.mock("@/lib/platform", async (original) => {
  const actual = await original<{ CAN: typeof Can }>();
  return { ...actual, CAN: { ...actual.CAN, openPlacesByKey: false } };
});

beforeAll(() => loadSampleData());

describe("the keys of a build that leaves the browser its own", () => {
  it("open no place", { timeout: 20_000 }, async () => {
    // Neither the sheet nor the palette offers the keys of places.
    const { at } = openApp("/home");
    await screen.findByText("Active share", undefined, { timeout: 8000 });
    for (const key of ["2", ","]) {
      const press = createEvent.keyDown(document.body, { key, ctrlKey: true });
      fireEvent(document.body, press);
      expect(press.defaultPrevented).toBe(false);
    }
    expect(at()).toBe("/home");

    fireEvent.keyDown(document.body, { key: "/", ctrlKey: true });
    const sheet = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    expect(within(sheet).queryByRole("region", { name: "Go to" })).toBeNull();
    expect(within(sheet).getByRole("region", { name: "Find" })).toBeDefined();
    fireEvent.keyDown(sheet, { key: "Escape" });

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    await screen.findByLabelText("Search games, notes, pages and actions");
    const journal = within(screen.getByRole("listbox")).getByText("Journal", { exact: true }).closest("li")!;
    expect(journal.textContent).not.toContain("Ctrl 2");
  });
});
