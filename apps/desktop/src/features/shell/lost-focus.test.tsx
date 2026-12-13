// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData("?update=1"));

describe("the focus where a part goes away", () => {
  it("returns to the note button", { timeout: 20_000 }, async () => {
    // A note saved or let go gives the focus back to its button.
    openApp("/library/game-2");
    const [add] = await screen.findAllByRole("button", { name: "Add a note" }, { timeout: 8000 });
    fireEvent.click(add);
    const field = await screen.findByLabelText("Note on this session");
    fireEvent.keyDown(field, { key: "Escape" });
    // The button mounts anew with the row's buttons.
    const again = screen.getAllByRole("button", { name: "Add a note" })[0];
    expect(document.activeElement).toBe(again);

    fireEvent.click(again);
    fireEvent.change(await screen.findByLabelText("Note on this session"), { target: { value: "Beat the boss" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(document.activeElement?.getAttribute("aria-label")).toBe("Edit the note"));
  });

  it("dismissed banner focuses the page", { timeout: 20_000 }, async () => {
    openApp("/home");
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }, { timeout: 8000 }));
    expect(document.activeElement?.tagName).toBe("MAIN");
  });
});
