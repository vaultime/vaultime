// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { screen, within } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import type { Session } from "@/lib/types";
import { loadSampleData, openApp } from "@/test/app";

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
const invoke: Invoke = (cmd, args) =>
  (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__.invoke(cmd, args);

beforeAll(() => loadSampleData());

describe("a hidden game that runs", () => {
  it("shows by no name", { timeout: 20_000 }, async () => {
    // Hides the game the sample plays now.
    const { sessions } = (await invoke("get_active_sessions")) as { sessions: Session[] };
    const gameId = sessions[0].game_id;
    const games = (await invoke("list_games")) as { id: string; title: string }[];
    const title = games.find((game) => game.id === gameId)!.title;
    await invoke("update_game", { id: gameId, input: { is_hidden: true } });

    openApp("/settings");
    expect(await screen.findByText("Tracking a hidden game", undefined, { timeout: 8000 })).toBeTruthy();
    const bar = screen.getByRole("contentinfo", { name: "Live session" });
    expect(within(bar).getByText("A hidden game")).toBeTruthy();
    expect(bar.textContent).not.toContain(title);
  });
});
