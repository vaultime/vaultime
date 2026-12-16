// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { DAY_MS, HOUR_MS } from "@/lib/constants";
import { describeSession } from "@/lib/session-lines";
import { formatDate } from "@/lib/time";
import type { GameStatus, PlayBefore, Session } from "@/lib/types";
import { at, session } from "@/test/sessions";
import {
  leftOffByGame,
  leftOffWords,
  offered,
  pickUpGames,
  quietSince,
  quietWords,
  type PickUpSource,
} from "./pick-up";

/** A game played last at `lastPlayedAt`, with a launcher's date from before Vaultime in `earlier`. */
const game = (id: string, status: GameStatus | null, lastPlayedAt: string | null, earlier: string | null = null) =>
  ({
    game: { id, metadata_json: "{}" },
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

  it("leaves stand-ins out", () => {
    // A stand-in holds play a backup brought without its game, also when set in progress.
    const standIn = (id: string, status: GameStatus | null) => {
      const each = game(id, status, "2026-12-14T20:00:00Z");
      return { ...each, game: { ...each.game, metadata_json: JSON.stringify({ stand_in: true }) } };
    };
    const games = [standIn("held", "playing"), standIn("lost", null), game("other", null, "2026-12-01T20:00:00Z")];
    expect(ids(pickUpGames(games, null))).toEqual(["other"]);
    expect(games.filter(offered).map((each) => each.game.id)).toEqual(["other"]);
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

describe("leftOffByGame", () => {
  // Lines newest first, as the journal's list of every session.
  const newer = session(at(2026, 12, 10, 20), 83, { id: "newer" });
  const older = session(at(2026, 12, 3, 20), 40, { id: "older" });
  const other = session(at(2026, 12, 1, 20), 30, { id: "other", game_id: "game-2" });
  const lines = [newer, older, other];
  const copy = session(at(2026, 12, 10, 20), 80, { id: "copy", counts_as_play: false });
  const copiesOf = (id: string): Session[] => (id === "newer" ? [copy] : []);

  it("takes each game's newest line", () => {
    const left = leftOffByGame(lines, copiesOf, { older: "An older note." });
    expect(left.get("game-1")).toEqual({ line: newer, note: null });
    expect(left.get("game-2")).toEqual({ line: other, note: null });
  });

  it("prefers the line's own note", () => {
    const left = leftOffByGame(lines, copiesOf, { newer: "Its own.", copy: "On the copy." });
    expect(left.get("game-1")?.note).toBe("Its own.");
  });

  it("takes a folded copy's note", () => {
    expect(leftOffByGame(lines, copiesOf, { copy: "On the copy." }).get("game-1")?.note).toBe("On the copy.");
  });

  it("skips another game's copy", () => {
    // One phone app can stand for two games.
    const stray = { ...copy, game_id: "game-2" };
    const left = leftOffByGame(lines, (id) => (id === "newer" ? [stray] : []), { copy: "On the copy." });
    expect(left.get("game-1")?.note).toBeNull();
  });

  it("skips open lines", () => {
    // Its game ended a moment ago, and the lines are not read again yet.
    const open = { ...session(at(2026, 12, 12, 20), 30, { id: "open" }), ended_at_wall: null };
    expect(leftOffByGame([open, ...lines], copiesOf, { open: "Still here." }).get("game-1")).toEqual({
      line: newer,
      note: null,
    });
  });
});

describe("leftOffWords", () => {
  const line = session(at(2026, 12, 10, 20), 83, { id: "line" });
  // Three weeks away from the game before it.
  const before: PlayBefore = {
    sessions_count: 4,
    previous_start: new Date(Date.parse(line.started_at_wall) - 21 * DAY_MS - HOUR_MS).toISOString(),
    previous_end: new Date(Date.parse(line.started_at_wall) - 21 * DAY_MS).toISOString(),
    earlier_ms: 0,
  };

  it("lets the note win", () => {
    expect(leftOffWords({ line, note: "At the bridge." }, before)).toBe("“At the bridge.”");
  });

  it("words the line as the journal", () => {
    // Without the title, with the time it counts kept on one line.
    const words = leftOffWords({ line, note: null }, before);
    expect(words).toBe(`${describeSession(line, { before }).before}, 1h\u00a023m`);
    expect(words).toMatch(/ after three weeks, /);
  });
});

describe("quietSince", () => {
  // Played last late on 30 September, by the clock of the zone.
  const last = new Date(2026, 8, 30, 23, 30);
  const playing = game("left", "playing", last.toISOString());

  it("turns on the sixtieth day", () => {
    expect(quietSince(playing, new Date(2026, 10, 28, 23, 59))).toBeNull();
    expect(quietSince(playing, new Date(2026, 10, 29, 0, 5))).toEqual(last);
  });

  it("leaves other games alone", () => {
    const now = new Date(2027, 0, 1);
    expect(quietSince(game("held", "on_hold", last.toISOString()), now)).toBeNull();
    expect(quietSince(game("other", null, last.toISOString()), now)).toBeNull();
  });

  it("counts launcher play", () => {
    // The launcher saw it played after Vaultime did, or only the launcher did.
    const now = new Date(2027, 0, 1);
    const later = new Date(2026, 11, 1, 20);
    expect(quietSince(game("later", "playing", last.toISOString(), later.toISOString()), now)).toBeNull();
    expect(quietSince(game("earlier", "playing", null, last.toISOString()), now)).toEqual(last);
  });
});

describe("quietWords", () => {
  it("names the month", () => {
    const since = new Date(2026, 7, 14, 20);
    expect(quietWords(since, new Date(2026, 11, 3))).toBe(`Not played since ${formatDate(since, { month: "short" })}`);
  });

  it("names another year", () => {
    // Left in October, read in January.
    const since = new Date(2025, 9, 12, 20);
    const words = quietWords(since, new Date(2026, 0, 5, 12));
    expect(words).toBe(`Not played since ${formatDate(since, { month: "short", year: "numeric" })}`);
    expect(words).toContain("2025");
  });
});
