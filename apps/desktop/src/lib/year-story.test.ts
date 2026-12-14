// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS, MINUTE_MS } from "@/lib/constants";
import { yearStats } from "@/lib/stats";
import { estimateYearPlay } from "@/test/play-estimates";
import { at, session } from "@/test/sessions";
import type { GameStatusChange, LauncherPlay, Session } from "@/lib/types";
import { chapterTitle, yearStory } from "./year-story";

const now = new Date(2026, 11, 20, 12, 0);

function storyOf(
  sessions: Session[],
  {
    launchers = [],
    changes = [],
    hidden = [],
  }: { launchers?: LauncherPlay[]; changes?: GameStatusChange[]; hidden?: string[] } = {},
) {
  return yearStory({
    stats: yearStats(2026, estimateYearPlay(sessions, 2026, now.getTime())),
    launchers,
    statusChanges: changes,
    named: (gameId) => !hidden.includes(gameId),
  });
}

function played(gameId: string, month: number, day: number, hour: number, minutes: number) {
  return session(at(2026, month, day, hour), minutes, { id: `${gameId}-${month}-${day}-${hour}`, game_id: gameId });
}

const year = [
  played("elden", 3, 2, 20, 120),
  played("elden", 3, 3, 20, 180),
  played("elden", 3, 4, 21, 60),
  played("elden", 7, 1, 20, 60),
  played("hades", 3, 5, 19, 90),
  played("hades", 5, 1, 14, 60),
  played("secret", 6, 1, 13, 400),
  played("balatro", 9, 9, 22, 45),
];

describe("yearStory", () => {
  it("tells every filled chapter", () => {
    const story = storyOf(year, {
      launchers: [
        { launcher: "steam", runtime_ms: 10 * HOUR_MS, games: [] },
        { launcher: null, runtime_ms: 2 * HOUR_MS, games: [] },
      ],
      changes: [{ id: "c1", game_id: "hades", status: "finished", changed_at: at(2026, 5, 2, 12) }],
    });
    expect(story.chapters).toEqual(["numbers", "game", "top", "longest", "week", "rhythm", "launchers", "finished"]);
    expect(story.daysPlayed).toBe(8);
    expect(story.firstDay).toEqual(new Date(2026, 2, 2));
    expect(story.lastDay).toEqual(new Date(2026, 8, 9));
  });

  it("names game of the year", () => {
    // It comes with its days, best month and longest session.
    const { game } = storyOf(year, { hidden: ["secret"] });
    expect(game).toMatchObject({
      gameId: "elden",
      activeMs: 420 * MINUTE_MS,
      runtimeMs: 420 * MINUTE_MS,
      days: 4,
      bestMonth: 2,
      longestSessionMs: 180 * MINUTE_MS,
    });
    expect(game?.share).toBeCloseTo(420 / 1015);
  });

  it("leaves out a hidden top game", () => {
    // The hidden game was active longest, so no other is the game of the year.
    const story = storyOf([...year, played("secret", 6, 2, 13, 100)], { hidden: ["secret"] });
    expect(story.game).toBeNull();
    expect(story.chapters).not.toContain("game");
    expect(story.top[0].gameId).toBe("elden");
    expect(story.top.map((game) => game.place)).toEqual([2, 3, 4]);
  });

  it("gives the top game its part", () => {
    // Hades beside Elden Ring for the hour both ran: half of that hour each,
    // while Hades ran two hours of its own.
    const story = storyOf([played("elden", 3, 2, 20, 60), played("hades", 3, 2, 20, 60), played("hades", 3, 3, 20, 60)]);
    expect(story.game).toMatchObject({ gameId: "hades", activeMs: 90 * MINUTE_MS, runtimeMs: 120 * MINUTE_MS });
    expect(story.game?.share).toBeCloseTo(0.75);
  });

  it("ranks games by active time", () => {
    // A game left running idle does not win.
    const idle = session(at(2026, 4, 1, 12), 600, {
      id: "idle-4-1",
      game_id: "idle",
      record_active_ms: 60 * MINUTE_MS,
      record_idle_ms: 540 * MINUTE_MS,
    });
    const story = storyOf([played("hades", 3, 5, 19, 120), idle]);
    expect(story.game).toMatchObject({ gameId: "hades", activeMs: 120 * MINUTE_MS, runtimeMs: 120 * MINUTE_MS });
    expect(story.top).toMatchObject([
      { gameId: "hades", activeMs: 120 * MINUTE_MS },
      { gameId: "idle", activeMs: 60 * MINUTE_MS },
    ]);
    expect(story.game?.share).toBeCloseTo(120 / 180);
  });

  it("hides hidden games from lists", () => {
    // Their time still counts in the hours played.
    const story = storyOf(year, { hidden: ["secret"] });
    expect(story.top.map((game) => game.gameId)).toEqual(["elden", "hades", "balatro"]);
    // The hidden game keeps its place, so the others keep their numbers.
    expect(story.top.map((game) => game.place)).toEqual([1, 3, 4]);
    expect(chapterTitle("top", story)).toBe("Your top four");
    expect(story.longest?.gameId).toBeUndefined();
    expect(story.chapters).not.toContain("longest");
    expect(story.playedMs).toBe(1015 * MINUTE_MS);
  });

  it("finds longest session and night", () => {
    // It also tells whether that session was a night.
    const { longest } = storyOf(year);
    expect(longest).toMatchObject({ gameId: "secret", runtimeMs: 400 * MINUTE_MS, night: false });
    expect(storyOf([played("elden", 3, 2, 21, 300)]).longest?.night).toBe(true);
    // An afternoon that runs past midnight counts as a night too.
    expect(storyOf([played("elden", 3, 2, 15, 600)]).longest?.night).toBe(true);
  });

  it("shows longest by counted time", () => {
    // A copy read for longer counts only part of its time.
    // A copy read for 85 minutes that counts 55 of them.
    const copy = session(at(2026, 3, 2, 20), 85, { id: "copy", game_id: "elden", counted_runtime_ms: 55 * MINUTE_MS });
    const { longest } = storyOf([copy, played("hades", 3, 5, 19, 40)]);
    expect(longest).toMatchObject({ gameId: "elden", runtimeMs: 55 * MINUTE_MS });
  });

  it("finds busiest week and games", () => {
    const { week } = storyOf(year);
    expect(week?.start).toEqual(new Date(2026, 2, 2));
    expect(week?.playedMs).toBe(450 * MINUTE_MS);
    expect(week?.daysPlayed).toBe(4);
    expect(week?.games.map((game) => [game.gameId, game.activeMs / MINUTE_MS])).toEqual([
      ["elden", 360],
      ["hades", 90],
    ]);
  });

  it("adds day hours across week", () => {
    const { hours } = storyOf([
      played("elden", 3, 2, 20, 60),
      played("elden", 3, 7, 20, 30),
      played("elden", 3, 8, 9, 30),
    ]);
    expect(hours[20]).toBe(90 * MINUTE_MS);
    expect(hours[9]).toBe(30 * MINUTE_MS);
    expect(hours[12]).toBe(0);
  });

  it("merges launchers by key", () => {
    // Each launcher gets its share of the time played.
    // Parts of the year's 1015 minutes, half a minute of it through GOG.
    const { launchers } = storyOf(year, {
      launchers: [
        { launcher: "steam", runtime_ms: 609 * MINUTE_MS, games: [] },
        { launcher: null, runtime_ms: 300 * MINUTE_MS, games: [] },
        { launcher: "manual", runtime_ms: 105.5 * MINUTE_MS, games: [] },
        { launcher: "gog", runtime_ms: 30 * 1000, games: [] },
      ],
    });
    expect(launchers.map((launcher) => launcher.launcher)).toEqual(["steam", "manual"]);
    expect(launchers[0].share).toBe(0.6);
    // The half minute left out stays out of the shares.
    expect(launchers[1].share).toBeCloseTo(405.5 / 1015);
  });

  it("lists finished games once", () => {
    // A game whose finished status was cleared stays out, and so does one on hold or dropped.
    const { finished } = storyOf(year, {
      changes: [
        { id: "1", game_id: "elden", status: "finished", changed_at: at(2026, 4, 1, 12) },
        { id: "2", game_id: "elden", status: "playing", changed_at: at(2026, 6, 1, 12) },
        { id: "3", game_id: "elden", status: "finished", changed_at: at(2026, 8, 1, 12) },
        { id: "4", game_id: "hades", status: "finished", changed_at: at(2026, 2, 1, 12) },
        { id: "5", game_id: "hades", status: "none", changed_at: at(2026, 2, 2, 12) },
        { id: "6", game_id: "balatro", status: "finished", changed_at: at(2025, 12, 30, 12) },
        { id: "7", game_id: "secret", status: "finished", changed_at: at(2026, 3, 1, 12) },
        { id: "8", game_id: "celeste", status: "on_hold", changed_at: at(2026, 5, 1, 12) },
        { id: "9", game_id: "celeste", status: "dropped", changed_at: at(2026, 7, 1, 12) },
      ],
      hidden: ["secret"],
    });
    expect(finished).toEqual([{ gameId: "elden", at: new Date(2026, 3, 1, 12) }]);
  });

  it("titles top and longest chapters", () => {
    // The top one takes its count and the longest when it was.
    const story = storyOf(year);
    expect(chapterTitle("top", story)).toBe("Your top four");
    expect(chapterTitle("longest", story)).toBe("The longest day");
    expect(chapterTitle("longest", storyOf([played("elden", 3, 2, 22, 60)]))).toBe("The longest night");
  });

  it("tells nothing without play", () => {
    const story = storyOf([]);
    expect(story.chapters).toEqual([]);
    expect(story.game).toBeNull();
    expect(story.week).toBeNull();
  });
});
