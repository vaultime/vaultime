// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS, STAND_IN_LAUNCHER } from "@/lib/constants";
import {
  BY_HAND,
  launcherCounts,
  launcherOfGame,
  launchersOfGame,
  launcherTitle,
  launcherWhere,
  timeOnLauncher,
} from "@/lib/launchers";
import type { EarlierPlaytime, Game, GameLink } from "@/lib/types";

const game = (id: string, launcher_source: string | null) => ({ id, launcher_source }) as Game;
const link = (game_id: string, linked_game_id: string, launcher_source: string | null, origin_device_id: string | null = null) =>
  ({ game_id, linked_game_id, launcher_source, origin_device_id }) as GameLink;

describe("launchers", () => {
  it("titles every launcher", () => {
    // The folder scan and games added by hand get titles too.
    expect(launcherTitle("epic")).toBe("Epic Games");
    expect(launcherTitle("folder_scan")).toBe("Found in folders");
    expect(launcherTitle(BY_HAND)).toBe("Added by hand");
    expect(launcherTitle("someday")).toBe("someday");
    expect(launcherWhere("gog")).toBe("through GOG");
    expect(launcherWhere("folder_scan")).toBe("in games found in folders");
    expect(launcherTitle("android")).toBe("Android");
    expect(launcherWhere("android")).toBe("on Android");
    expect(launcherWhere(BY_HAND)).toBe("in games added by hand");
    expect(launcherTitle(STAND_IN_LAUNCHER)).toBe("Stand-ins");
    expect(launcherWhere(STAND_IN_LAUNCHER)).toBe("in stand-ins");
  });

  it("counts stand-ins apart", () => {
    // A stand-in names no launcher, and no player added it.
    const standIn = { ...game("lost", null), metadata_json: '{"stand_in":true}' };
    expect(launcherOfGame(standIn)).toBe(STAND_IN_LAUNCHER);
    expect(launcherOfGame(game("tetris", null))).toBeNull();
    expect(launchersOfGame(standIn, [])).toEqual([STAND_IN_LAUNCHER]);
    const linked = { ...link("lost", "tetris", null), stand_in: true };
    expect(launchersOfGame(game("tetris", null), [linked])).toEqual([BY_HAND, STAND_IN_LAUNCHER]);
  });

  it("earlier time stays on launcher", () => {
    // Time a launcher counted before Vaultime adds to that launcher alone.
    const played = {
      launcherMs: { steam: 10 * HOUR_MS, gog: 4 * HOUR_MS },
      earlier: { source: "steam", earlier_ms: 30 * HOUR_MS } as EarlierPlaytime,
    };
    expect(timeOnLauncher(played, "steam")).toBe(40 * HOUR_MS);
    expect(timeOnLauncher(played, "gog")).toBe(4 * HOUR_MS);
    expect(timeOnLauncher(played, "epic")).toBe(0);
  });

  it("counts launchers of every copy", () => {
    // Copies here and on another PC both count.
    const links = [
      link("cyberpunk-gog", "cyberpunk", "gog"),
      link("cyberpunk-laptop", "cyberpunk", "steam", "laptop"),
      link("tetris-laptop", "tetris", "folder_scan", "laptop"),
    ];
    expect(launchersOfGame(game("cyberpunk", "steam"), links)).toEqual(["steam", "gog"]);
    expect(launchersOfGame(game("tetris", null), links)).toEqual([BY_HAND, "folder_scan"]);
  });

  it("lists launchers by game count", () => {
    // The folder scan and games added by hand come last.
    const counts = launcherCounts([
      { launchers: ["steam", "gog"] },
      { launchers: ["steam"] },
      { launchers: ["folder_scan"] },
      { launchers: ["folder_scan"] },
      { launchers: ["folder_scan"] },
      { launchers: [BY_HAND] },
      { launchers: [STAND_IN_LAUNCHER] },
      { launchers: [STAND_IN_LAUNCHER] },
      { launchers: ["epic"] },
    ]);
    expect(counts).toEqual([
      { launcher: "steam", count: 2 },
      { launcher: "epic", count: 1 },
      { launcher: "gog", count: 1 },
      { launcher: "folder_scan", count: 3 },
      { launcher: STAND_IN_LAUNCHER, count: 2 },
      { launcher: BY_HAND, count: 1 },
    ]);
  });
});
