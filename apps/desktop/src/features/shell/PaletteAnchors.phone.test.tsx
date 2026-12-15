// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

// What a phone can do, as platform.test.ts lists it.
vi.mock("@/lib/platform", async (original) => {
  const actual = await original<typeof import("@/lib/platform")>();
  const left = ["readSteam", "runInBackground", "sizeWindow", "trackLive", "updateItself", "useFiles", "watchPrograms"];
  return {
    ...actual,
    PHONE: true,
    DEVICE: "device",
    ANY_DEVICE: "device",
    CAN: Object.fromEntries(Object.entries(actual.CAN).map(([name, can]) => [name, can && !left.includes(name)])),
  };
});

beforeAll(() => loadSampleData("?android=1"));

const field = () => screen.findByLabelText("Search games, notes, pages and actions");
const palette = () => screen.queryByRole("dialog", { name: "Command palette" });

describe("the command palette on a phone", () => {
  it("links every setting to its section", { timeout: 20_000 }, async () => {
    const { at } = openApp("/settings");
    await screen.findByRole("heading", { level: 2, name: "This device" }, { timeout: 8000 });
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const settings = within(await screen.findByRole("listbox"))
      .getAllByRole("option")
      .filter((option) => option.lastElementChild?.textContent === "Setting")
      .map((option) => option.querySelector("span > span")!.textContent!);
    expect(settings).toEqual(expect.arrayContaining(["This device", "Other devices"]));
    fireEvent.keyDown(await field(), { key: "Escape" });

    for (const label of settings) {
      fireEvent.keyDown(window, { key: "k", ctrlKey: true });
      fireEvent.change(await field(), { target: { value: label } });
      fireEvent.click(within(screen.getByRole("listbox")).getByText(label, { exact: true }));
      await waitFor(() => expect(palette()).toBeNull());
      const anchor = at().split("#")[1];
      expect(document.getElementById(anchor), label).not.toBeNull();
    }
  });
});
