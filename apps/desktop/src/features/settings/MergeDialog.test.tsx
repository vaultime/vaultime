// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import type { Game, GameChoice, MergeGame, MergePreview, MergeSummary } from "@/lib/types";
import { MergeDialog } from "./MergeDialog";

const PREVIEW: MergePreview = {
  backup_path: "",
  backup_created_at: "2026-10-20T10:00:00.000Z",
  device_id: "laptop",
  device_name: "Laptop",
  new_sessions: 2,
  copies_here: 0,
  grown_sessions: 0,
  already_here: 0,
  newer_here: 0,
  removed_here: 0,
  running_there: 0,
  failing: 0,
  unknown_keys: false,
  first_merge: false,
  vouched_now: 0,
  own_failing: 0,
  overlapping_manual: 0,
  conflicts: [],
  games: [],
};

const SUMMARY: MergeSummary = {
  device_id: "laptop",
  device_name: "Laptop",
  sessions_added: 2,
  sessions_grown: 0,
  sessions_vouched: 0,
  failing: 0,
  games_added: 0,
  games_linked: 0,
  safety_backup_path: null,
};

/** A game that comes along, most likely `suggested` here by its title. */
function coming(game_id: string, title: string, hidden: boolean, suggested: string | null = null): MergeGame {
  return {
    game_id,
    title,
    launcher_source: null,
    sessions: 1,
    runtime_ms: 60_000,
    suggested_game_id: suggested,
    suggested_because: suggested ? "title" : null,
    counts_as: null,
    counts_as_title: null,
    same_app: false,
    hidden,
  };
}

/** A game of this PC. */
function ours(id: string, title: string, is_hidden: boolean): Game {
  return { id, title, is_hidden, origin_device_id: null, metadata_json: "{}" } as Game;
}

describe("the merge dialog", () => {
  afterEach(cleanup);

  it("counts hidden games without titles", async () => {
    const mergeWith = vi.fn<(choices: GameChoice[], trust: boolean) => Promise<MergeSummary>>(async () => SUMMARY);
    const preview = { ...PREVIEW, games: [coming("hades", "Hades", false), coming("garden", "Garden", true, "mine")] };
    const library = {
      games: [ours("mine", "Garden", true), ours("celeste", "Celeste", false)],
    } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
    render(
      <LibraryContext.Provider value={library}>
        <MergeDialog
          preview={preview}
          readAgain={vi.fn(async () => preview)}
          mergeWith={mergeWith}
          onClose={vi.fn()}
          onMerged={vi.fn()}
        />
      </LibraryContext.Provider>,
    );

    expect(screen.getByText("Hades")).toBeTruthy();
    expect(screen.getByText("And 1 hidden game")).toBeTruthy();
    expect(screen.queryByText(/Garden/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Hades: Its own game" }));
    await screen.findByText("Same as Celeste");
    expect(screen.queryByText(/Garden/)).toBeNull();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });

    // Unseen, it still counts as the game it most likely is, which stays out of sight.
    fireEvent.click(screen.getByRole("button", { name: "Merge" }));
    await waitFor(() => expect(mergeWith).toHaveBeenCalled());
    expect(mergeWith.mock.calls[0][0]).toContainEqual({ game_id: "garden", linked_game_id: "mine" });
  });

  it("stays open while a merge runs", async () => {
    let finish: (summary: MergeSummary) => void = () => {};
    const mergeWith = vi.fn(() => new Promise<MergeSummary>((resolve) => (finish = resolve)));
    const onClose = vi.fn();
    const onMerged = vi.fn();
    const library = { games: [] } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
    render(
      <LibraryContext.Provider value={library}>
        <MergeDialog
          preview={PREVIEW}
          readAgain={vi.fn(async () => PREVIEW)}
          mergeWith={mergeWith}
          onClose={onClose}
          onMerged={onMerged}
        />
      </LibraryContext.Provider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Merge" }));
    const cancel = screen.getByRole("button", { name: "Cancel" });
    await waitFor(() => expect(cancel.hasAttribute("disabled")).toBe(true));
    fireEvent.click(cancel);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();

    finish(SUMMARY);
    await waitFor(() => expect(onMerged).toHaveBeenCalled());
    await waitFor(() => expect(cancel.hasAttribute("disabled")).toBe(false));
  });
});
