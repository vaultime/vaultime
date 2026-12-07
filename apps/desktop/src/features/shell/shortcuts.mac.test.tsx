// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  MAC: true,
  shortcutLabel: (key: string) => `⌘${key}`,
}));

beforeAll(() => loadSampleData());

const command = (key: string, target: Element = document.body) => fireEvent.keyDown(target, { key, metaKey: true });
const heading = (name: string) => screen.findByRole("heading", { level: 1, name }, { timeout: 8000 });

describe("the keys of a Mac", () => {
  it("go back and forward with Command and a bracket, but not from a field", { timeout: 20_000 }, async () => {
    const { at, navigate } = openApp("/home");
    await screen.findByText("Active share", undefined, { timeout: 8000 });
    navigate("/stats");
    await heading("This year");
    command("[");
    await waitFor(() => expect(at()).toBe("/home"));
    command("]");
    await waitFor(() => expect(at()).toBe("/stats"));

    navigate("/library");
    command("[", await screen.findByLabelText("Find a game", undefined, { timeout: 8000 }));
    expect(at()).toBe("/library");
  });

  it("list going back and forward among the shortcuts", { timeout: 20_000 }, async () => {
    openApp("/stats");
    await heading("This year");
    command("/");
    const sheet = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    expect(within(sheet).getByText("Back").nextElementSibling?.textContent).toBe("⌘[");
    expect(within(sheet).getByText("Forward").nextElementSibling?.textContent).toBe("⌘]");
  });
});
