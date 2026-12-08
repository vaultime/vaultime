// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import type { Game } from "@/lib/types";
import { DeleteGameDialog } from "./DeleteGameDialog";

const core = vi.hoisted(() => ({
  deleteGame: vi.fn(async () => {}),
  ignoreProgram: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => core);

const HADES = { id: "hades", title: "Hades", executable_path: "C:/Games/Hades/Hades.exe" } as Game;

function show(game: Game | null = HADES) {
  const library = { links: [], thisDeviceId: "desktop" } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  const onClose = vi.fn();
  const onDeleted = vi.fn();
  render(
    <LibraryContext.Provider value={library}>
      <DeleteGameDialog game={game} onClose={onClose} onDeleted={onDeleted} />
    </LibraryContext.Provider>,
  );
  return { onClose, onDeleted };
}

describe("DeleteGameDialog", () => {
  beforeEach(() => {
    core.deleteGame.mockClear();
    core.ignoreProgram.mockClear();
  });

  it("deletes the game", async () => {
    const { onClose, onDeleted } = show();
    fireEvent.click(screen.getByRole("button", { name: "Delete game" }));
    await waitFor(() => expect(onDeleted).toHaveBeenCalledOnce());
    expect(core.deleteGame).toHaveBeenCalledWith("hades");
    expect(core.ignoreProgram).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("ignores its program first", async () => {
    const { onDeleted } = show();
    fireEvent.click(screen.getByRole("checkbox", { name: /It is not a game/ }));
    fireEvent.click(screen.getByRole("button", { name: "Delete game" }));
    await waitFor(() => expect(onDeleted).toHaveBeenCalledOnce());
    expect(core.ignoreProgram).toHaveBeenCalledWith("C:/Games/Hades/Hades.exe", "Hades");
    expect(core.ignoreProgram.mock.invocationCallOrder[0]).toBeLessThan(core.deleteGame.mock.invocationCallOrder[0]);
  });

  it("names the step that failed", async () => {
    core.deleteGame.mockRejectedValueOnce(new Error("the database is busy"));
    const { onClose, onDeleted } = show();
    fireEvent.click(screen.getByRole("button", { name: "Delete game" }));
    expect(await screen.findByText("Could not delete the game: The database is busy")).toBeTruthy();
    expect(onDeleted).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("offers no checkbox without a program", () => {
    show({ ...HADES, executable_path: null });
    expect(screen.queryByRole("checkbox")).toBeNull();
  });
});
