// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { screen } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import { launcherKey, launcherWhere } from "@/lib/launchers";
import type { Game } from "@/lib/types";
import { loadSampleData, openApp } from "@/test/app";

beforeAll(() => loadSampleData());

describe("the library", () => {
  it("speaks of a launcher's part", { timeout: 20_000 }, async () => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
    const answer = internals.invoke;
    const games = (await answer("list_games")) as Game[];
    const first = games.find((game) => game.launcher_source !== null && !game.is_hidden);
    if (!first) throw new Error("the sample library has no game from a launcher");
    const launcher = launcherKey(first.launcher_source);
    // Seven hours through the launcher, all of them the game's part.
    internals.invoke = async (cmd, args) => {
      if (cmd !== "get_launcher_play") return answer(cmd, args);
      return [{ launcher: first.launcher_source, runtime_ms: 7 * HOUR_MS, games: [{ game_id: first.id, runtime_ms: 7 * HOUR_MS }] }];
    };
    try {
      openApp(`/library?launcher=${launcher}`);
      const sentence = await screen.findByText(`Seven hours ${launcherWhere(launcher)}, all of it in`, { exact: false }, {
        timeout: 8000,
      });
      expect(sentence.textContent).toContain(first.title);
    } finally {
      internals.invoke = answer;
    }
  });

  it("marks a stand-in", { timeout: 20_000 }, async () => {
    openApp("/library");
    const mark = await screen.findByText("Stand-in", undefined, { timeout: 8000 });
    expect(mark.closest("a")?.getAttribute("href")).toBe("/library/stand-in");
    // Only the stand-in has the mark.
    expect(screen.getAllByText("Stand-in")).toHaveLength(1);
  });
});
