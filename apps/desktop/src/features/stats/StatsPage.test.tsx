// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen } from "@testing-library/react";
import { beforeAll, describe, it } from "vitest";
import { loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());

const heading = (name: string | RegExp, level = 1) =>
  screen.findByRole("heading", { level, name }, { timeout: 8000 });

/** Stats opened from Home, at a place of the history of its own. */
async function openStats() {
  const { navigate } = openApp("/home");
  act(() => navigate("/stats"));
  await heading("This year");
  return navigate;
}

describe("the stats page", () => {
  it("keeps the year stepped to when back returns to it", { timeout: 20_000 }, async () => {
    const navigate = await openStats();
    fireEvent.click(screen.getByRole("button", { name: "Previous year" }));
    await heading("Last year");

    act(() => navigate("/library/game-2"));
    await heading("Recent sessions", 2);
    act(() => navigate(-1));
    await heading("Last year");
  });
});
