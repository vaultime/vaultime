// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { foldText } from "@/lib/search";
import { CommandPalette } from "./CommandPalette";

// Counts how often the palette folds a note.
vi.mock("@/lib/search", async (importOriginal) => {
  const search = await importOriginal<typeof import("@/lib/search")>();
  return { ...search, foldText: vi.fn(search.foldText) };
});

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
const library = vi.hoisted(() => ({
  visible: [] as unknown[],
  sessions: [] as unknown[],
  notes: {} as Record<string, string>,
  // One object, as the library keeps it between reads.
  folded: { lines: {}, unshown: new Set(), own: {} },
}));
vi.mock("@/features/library/library-context", async (original) => ({
  ...(await original<object>()),
  useLibrary: () => ({
    visible: library.visible,
    summaries: library.visible,
    sessions: library.sessions,
    folded: library.folded,
    notes: library.notes,
    today: "2026-12-04",
    setStatus: vi.fn(),
    setFavorite: vi.fn(),
    refresh: vi.fn(),
  }),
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
  fireEvent.change(screen.getByLabelText("Search games, notes, pages and actions"), { target: { value: query } });
  return within(screen.getByRole("listbox"))
    .queryAllByRole("option")
    .map((row) => row.textContent ?? "");
}

describe("the command palette on a phone", () => {
  beforeEach(() => {
    library.visible = [];
    library.sessions = [];
    library.notes = {};
  });

  it("finds notes", () => {
    // A note on a phone's play of a game picked among its apps.
    library.visible = [{ game: { id: "mini", title: "Mini Motorways", is_hidden: false }, launchers: [], otherTitles: [], totalMs: 0, cover: null }];
    library.sessions = [{ id: "read", game_id: "mini", started_at_wall: "2026-11-27T19:30:00Z" }];
    library.notes = { read: "Three lanes into the old town before it jammed." };
    render(
      <MemoryRouter>
        <CommandPalette open onOpenChange={() => {}} fullScreen />
      </MemoryRouter>,
    );
    const [note] = rows("old town").filter((row) => row.endsWith("Note"));
    expect(note).toMatch(/Three lanes into the old town before it jammed\.Mini Motorways, .*27.*Note$/);
  });

  it("keeps notes folded as totals move", () => {
    const shown = (totalMs: number) => [{ game: { id: "mini", title: "Mini Motorways", is_hidden: false }, launchers: [], otherTitles: [], totalMs, cover: null }];
    library.visible = shown(0);
    library.sessions = [{ id: "read", game_id: "mini", started_at_wall: "2026-11-27T19:30:00Z" }];
    library.notes = { read: "Three lanes into the old town before it jammed." };
    const palette = () => (
      <MemoryRouter>
        <CommandPalette open onOpenChange={() => {}} fullScreen />
      </MemoryRouter>
    );
    vi.mocked(foldText).mockClear();
    const view = render(palette());
    const folds = vi.mocked(foldText).mock.calls.length;
    // The minute read while a game runs brings new totals, the same games.
    library.visible = shown(60_000);
    view.rerender(palette());
    expect(rows("old town").filter((row) => row.endsWith("Note"))).toHaveLength(1);
    expect(vi.mocked(foldText).mock.calls.length).toBe(folds);
  });

  it("lists launchers where no rail does", () => {
    // A game of a PC merged in, from Steam.
    library.visible = [{ game: { id: "hades", title: "Hades", is_hidden: false }, launchers: ["steam"], otherTitles: [], totalMs: 0, cover: null }];
    const palette = (listLaunchers: boolean) => (
      <MemoryRouter>
        <CommandPalette open onOpenChange={() => {}} listLaunchers={listLaunchers} />
      </MemoryRouter>
    );
    const view = render(palette(true));
    const launchers = () => within(screen.getByRole("listbox")).queryAllByText("Steam", { exact: true });
    expect(launchers()).toHaveLength(1);
    view.rerender(palette(false));
    expect(launchers()).toHaveLength(0);
  });

  it("saves files, picks no program", () => {
    // A backup and the exports go out as files.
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

  it("offers sync with home computer", () => {
    // The computer shows the code to pair with, so the phone offers none.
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
