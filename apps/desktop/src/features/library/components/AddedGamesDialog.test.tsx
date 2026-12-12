// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AddedGame } from "@/lib/types";
import { AddedGamesDialog } from "./AddedGamesDialog";

const core = vi.hoisted(() => ({
  deleteGame: vi.fn(async () => true),
  linkAddedGame: vi.fn(async () => {}),
  keepAddedGames: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => core);

function added(id: string, title: string, sameAs: string | null = null): AddedGame {
  return {
    game_id: id,
    title,
    executable_path: `C:/Epic Games/${title}/${title}.exe`,
    source: "epic",
    same_game: sameAs ? { game_id: `${sameAs}-steam`, title: sameAs, launcher_source: "steam" } : null,
    sessions: 0,
    installs_going: 0,
    linked_elsewhere: 0,
  };
}

/** Played twice, as the core counted with the list. */
const ALAN_WAKE = { ...added("alan", "Alan Wake 2"), sessions: 2 };
const CELESTE = added("celeste", "Celeste", "Celeste");

function show(games: AddedGame[] = [ALAN_WAKE, CELESTE]) {
  const onClose = vi.fn();
  const onChanged = vi.fn();
  render(<AddedGamesDialog added={games} onClose={onClose} onChanged={onChanged} />);
  return { onClose, onChanged };
}

function answer(title: string, choice: string | RegExp) {
  const group = screen.getByRole("radiogroup", { name: `What to do with ${title}` });
  fireEvent.click(within(group).getByRole("radio", { name: choice }));
}

describe("AddedGamesDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("lists the games with their play", () => {
    show();
    expect(screen.getByText("Added to your library")).toBeTruthy();
    expect(screen.getByText("2 sessions")).toBeTruthy();
    expect(screen.getByText("Not played yet")).toBeTruthy();
  });

  it("keeps every game on close", async () => {
    const { onClose } = show();
    answer("Alan Wake 2", "Remove");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(core.keepAddedGames).toHaveBeenCalledWith(["alan", "celeste"]);
    expect(core.deleteGame).not.toHaveBeenCalled();
  });

  it("asks before removing a played game", async () => {
    const { onClose, onChanged } = show();
    answer("Alan Wake 2", "Remove");
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.getByText("Remove Alan Wake 2?")).toBeTruthy();
    expect(screen.getByText("2 sessions")).toBeTruthy();
    expect(core.deleteGame).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Remove game" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(core.deleteGame).toHaveBeenCalledWith("alan");
    expect(core.keepAddedGames).toHaveBeenCalledWith(["alan", "celeste"]);
    expect(onChanged).toHaveBeenCalledOnce();
  });

  it("names the installs that go too", () => {
    show([{ ...CELESTE, installs_going: 1 }]);
    answer("Celeste", "Remove");
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.getByText("Remove Celeste?")).toBeTruthy();
    expect(screen.getByText(/The other install linked to it goes too/)).toBeTruthy();
  });

  it("removes an unplayed game at once", async () => {
    const { onClose } = show();
    answer("Celeste", "Remove");
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(core.deleteGame).toHaveBeenCalledWith("celeste");
  });

  it("makes a game count as another", async () => {
    const { onClose } = show();
    expect(within(screen.getByRole("radiogroup", { name: "What to do with Alan Wake 2" })).queryByText(/Counts as/)).toBeNull();
    answer("Celeste", "Counts as Celeste");
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(core.linkAddedGame).toHaveBeenCalledWith("celeste", "Celeste-steam");
    expect(core.deleteGame).not.toHaveBeenCalled();
  });

  it("names the step that failed", async () => {
    core.deleteGame.mockRejectedValueOnce(new Error("the credential store is locked"));
    const { onClose } = show();
    answer("Celeste", "Remove");
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(await screen.findByText("Could not remove Celeste: The credential store is locked")).toBeTruthy();
    expect(core.keepAddedGames).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});
