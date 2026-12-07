// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType, ReactNode } from "react";
import { act, render, renderHook, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { LibraryHero } from "@/features/library/components/LibraryHero";
import { LibraryContext, type GameSummary } from "@/features/library/library-context";
import { MINUTE_MS } from "@/lib/constants";
import type { GameLink } from "@/lib/types";
import { useHeldBack } from "./held-back";
import { noteUsage } from "./usage-status";

function library(links: Partial<GameLink>[] = []) {
  const value = { links } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  return ({ children }: { children: ReactNode }) => (
    <LibraryContext.Provider value={value}>{children}</LibraryContext.Provider>
  );
}

function play(game_id: string, untilMinute: number, minutes: number) {
  const until_ms = untilMinute * MINUTE_MS;
  return { game_id, from_ms: until_ms - minutes * MINUTE_MS, until_ms, in_front_ms: minutes * MINUTE_MS };
}

describe("play a phone's read holds back", () => {
  afterEach(() => {
    noteUsage({ waiting: [] });
  });

  it("is one entry per game the library shows, latest first", () => {
    const { result } = renderHook(useHeldBack, { wrapper: library([{ game_id: "hades-phone", linked_game_id: "hades" }]) });
    expect(result.current).toEqual([]);
    act(() => noteUsage({ waiting: [play("hades-phone", 30, 10), play("tetris", 40, 5), play("hades", 50, 2)] }));
    expect(result.current).toEqual([
      { gameId: "hades", untilMs: 50 * MINUTE_MS, inFrontMs: 12 * MINUTE_MS },
      { gameId: "tetris", untilMs: 40 * MINUTE_MS, inFrontMs: 5 * MINUTE_MS },
    ]);
  });

  it("is what the hero of Home says the game was just played for", () => {
    // The title fits itself once the fonts are in, which happy-dom has none of.
    Object.defineProperty(document, "fonts", { value: { ready: Promise.resolve() }, configurable: true });
    const summary = {
      game: { id: "hades", title: "Hades" },
      tint: {},
      totalMs: 0,
      lastPlayedAt: null,
    } as unknown as GameSummary;
    render(
      <MemoryRouter>
        <LibraryHero kind="game" summary={summary} playing="just" weekRuntimeMs={0} />
      </MemoryRouter>,
    );
    expect(screen.getByText("Just played")).toBeTruthy();
    expect(screen.queryByText("Playing now")).toBeNull();
  });
});
