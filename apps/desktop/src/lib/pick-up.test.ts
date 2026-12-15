// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { GameStatus } from "@/lib/types";
import { pickUpGames, type PickUpSource } from "./pick-up";

/** A game played last at `lastPlayedAt`, with a launcher's date from before Vaultime in `earlier`. */
const game = (id: string, status: GameStatus | null, lastPlayedAt: string | null, earlier: string | null = null) =>
  ({
    game: { id },
    status,
    lastPlayedAt,
    earlier: earlier ? { last_played_at: earlier } : null,
  }) satisfies PickUpSource;

const ids = (games: PickUpSource[]) => games.map((each) => each.game.id);

describe("pickUpGames", () => {
  it("puts games in progress first", () => {
    // Each kind by last played, a game in progress never played last of its kind.
    const games = [
      game("recent", null, "2026-12-14T20:00:00Z"),
      game("never", "playing", null),
      game("held", "on_hold", "2026-06-01T20:00:00Z"),
      game("playing", "playing", "2026-11-01T20:00:00Z"),
      game("older", "backlog", "2026-10-01T20:00:00Z"),
    ];
    expect(ids(pickUpGames(games, null))).toEqual(["playing", "held", "never", "recent", "older"]);
  });

  it("leaves done games out", () => {
    // Also when played last.
    const games = [
      game("finished", "finished", "2026-12-14T20:00:00Z"),
      game("dropped", "dropped", "2026-12-13T20:00:00Z"),
      game("other", null, "2026-12-01T20:00:00Z"),
    ];
    expect(ids(pickUpGames(games, null))).toEqual(["other"]);
  });

  it("leaves the hero's game out", () => {
    const games = [game("hero", "playing", "2026-12-14T20:00:00Z"), game("other", null, "2026-12-01T20:00:00Z")];
    expect(ids(pickUpGames(games, "hero"))).toEqual(["other"]);
  });

  it("leaves unplayed others out", () => {
    // A game Vaultime saw no play of comes only when set in progress.
    const games = [game("unplayed", null, null), game("waiting", "backlog", null, "2025-01-10T20:00:00Z")];
    expect(ids(pickUpGames(games, null))).toEqual([]);
  });

  it("dates play before Vaultime", () => {
    // A game in progress with only earlier playtime goes by its launcher's date.
    const games = [
      game("tracked", "playing", "2026-03-01T20:00:00Z"),
      game("earlier", "playing", null, "2026-08-01T20:00:00Z"),
      game("undated", "on_hold", null),
    ];
    expect(ids(pickUpGames(games, null))).toEqual(["earlier", "tracked", "undated"]);
  });

  it("takes the newer launcher date", () => {
    // Played without Vaultime since, as the launcher's form of a date says.
    const games = [
      game("tracked", "playing", "2026-09-01T20:00:00.000Z"),
      game("launcher", "playing", "2026-03-01T20:00:00.000Z", "2026-10-01T20:00:00+00:00"),
      game("older", "on_hold", "2026-08-01T20:00:00.000Z", "2026-02-01T20:00:00+00:00"),
    ];
    expect(ids(pickUpGames(games, null))).toEqual(["launcher", "tracked", "older"]);
  });
});
