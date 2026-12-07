// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { CommandPalette } from "./CommandPalette";

vi.mock("@/lib/platform", async (original) => {
  const actual = await original<{ CAN: typeof Can }>();
  return {
    ...actual,
    PHONE: true,
    DEVICE: "device",
    ANY_DEVICE: "device",
    CAN: { ...actual.CAN, useFiles: false, saveFiles: true },
  };
});
vi.mock("@/features/library/library-context", async (original) => ({
  ...(await original<object>()),
  useLibrary: () => ({ visible: [], summaries: [], today: "2026-12-04", setStatus: vi.fn(), setFavorite: vi.fn(), refresh: vi.fn() }),
}));
vi.mock("@/features/updates/update-context", async (original) => ({
  ...(await original<object>()),
  useUpdates: () => ({ managedBy: null, check: vi.fn() }),
}));
vi.mock("@/features/cloud/cloud-context", async (original) => ({
  ...(await original<object>()),
  useCloudSession: () => ({ enabled: false }),
}));

/** The rows the palette lists for `query`, by their label and hint. */
function rows(query: string): string[] {
  fireEvent.change(screen.getByLabelText("Search games, pages and actions"), { target: { value: query } });
  return within(screen.getByRole("listbox"))
    .queryAllByRole("option")
    .map((row) => row.textContent ?? "");
}

describe("the command palette on a phone", () => {
  it("saves a backup and the exports as files, but picks no program", () => {
    render(
      <MemoryRouter>
        <CommandPalette open onOpenChange={() => {}} />
      </MemoryRouter>,
    );
    expect(rows("Save a backup").join()).toContain("Save everything now as one file");
    expect(rows("Local backups").join()).toContain("Save and restore a backup file");
    expect(rows("Export as").join()).toMatch(/CSV.*JSON|JSON.*CSV/);
    expect(rows("Add a game")).toEqual([]);
  });

  it("says a phone syncs with a computer at home, which shows the code to pair with", () => {
    render(
      <MemoryRouter>
        <CommandPalette open onOpenChange={() => {}} />
      </MemoryRouter>,
    );
    const devices = rows("Devices at home").join();
    expect(devices).toContain("Sync with your computer over your network at home");
    expect(devices).not.toContain("Pair a phone");
  });
});
