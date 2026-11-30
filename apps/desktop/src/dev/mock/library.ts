// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The sample library: its games and the sessions played over more than a year.

import { DAY_MS, HOUR_MS, MINUTE_MS, SECOND_MS } from "@/lib/constants";
import { DEMO } from "@/lib/demo";
import { iso, now, params, scenario } from "@/dev/mock/scenario";
import type { Game, Session } from "@/lib/types";

const MADE_UP_TITLES = ["Velvet Static", "Kessler Line", "Wild Ante", "Moss & Marrow", "Sundown Rally", "Lanternbrook", "Mournhollow"];
// The demo shows the made-up games only.
const titles = DEMO
  ? MADE_UP_TITLES
  : scenario === "covers"
    ? ["Balatro", "Hades II", "Slay the Spire 2", "Ghost of Tsushima Director's Cut", "Sun Haven", "Counter-Strike 2", "Crab Champions"]
    : scenario === "fictional"
      ? MADE_UP_TITLES
      : ["Elden Ring", "Hades II", "Balatro", "Hollow Knight", "Celeste", "Stardew Valley", "Outer Wilds"];
export const coverFiles = scenario === "covers" || scenario === "fictional";

export const games: Game[] = titles.map((title, index) => ({
  id: `game-${index + 1}`,
  title,
  executable_path: `C:\\Games\\${title}\\${title.replace(/\s/g, "")}.exe`,
  install_folder: `C:\\Games\\${title}`,
  launcher_source: index < 4 ? "steam" : index === 4 ? "epic" : "folder_scan",
  metadata_json: "{}",
  is_hidden: params.get("hidden") === "1" && title === "Celeste",
  created_at: iso(now - 90 * DAY_MS),
  updated_at: iso(now - 90 * DAY_MS),
  origin_device_id: null,
}));

/** The cover file of each sample game for ?mock=covers and ?mock=fictional. Games added in the preview have none. */
export const coverFiles_ = new Map(
  games.map((game, index) => [
    game.id,
    scenario === "fictional" ? `${game.title.toLowerCase().replace(/[^a-z]/g, "")}.jpg` : `${index + 1}.jpg`,
  ]),
);

/** A session as stored, before the core works out what counts of it. */
export type Recorded = Omit<
  Session,
  "counted_runtime_ms" | "counted_active_ms" | "counted_idle_ms" | "set_aside_ms" | "set_aside_active_ms" | "set_aside_idle_ms"
>;

/** A session as the core sends it. Nothing steps aside here, so all of it counts. */
export function counted(session: Recorded): Session {
  return {
    set_aside_ms: 0,
    set_aside_active_ms: 0,
    set_aside_idle_ms: 0,
    ...session,
    counted_runtime_ms: session.runtime_ms,
    counted_active_ms: session.active_ms,
    counted_idle_ms: session.idle_ms,
  };
}

// Over a year of weekday evenings and weekend afternoons, weighted towards the
// first games, with a quiet summer break and one game often left running.
const sessions: Recorded[] = [];
let seed = 7;
const random = () => {
  seed = (seed * 16807) % 2147483647;
  return seed / 2147483647;
};
const HISTORY_DAYS = 420;
const LEFT_RUNNING = titles[5];
for (let day = HISTORY_DAYS; day >= 1; day -= 1) {
  const weekday = new Date(now - day * DAY_MS).getDay();
  const weekend = weekday === 0 || weekday === 6;
  const summerBreak = day > 120 && day < 135;
  const chance = summerBreak ? 0.05 : weekend ? 0.85 : 0.6;
  const plays = random() < chance ? 1 + Math.floor(random() * (weekend ? 3 : 2)) : 0;
  for (let play = 0; play < plays; play += 1) {
    const game = games[Math.min(Math.floor(random() * random() * titles.length), titles.length - 1)];
    const firstHour = weekend ? 12 : 18;
    const start = now - day * DAY_MS + (firstHour + play * 2.5 + random()) * HOUR_MS - (now % DAY_MS);
    const runtime = Math.round((0.3 + random() * (weekend ? 4.2 : 3)) * HOUR_MS);
    const idleShare = game.title === LEFT_RUNNING ? 0.35 + random() * 0.2 : 0.05 + random() * 0.15;
    const idle = Math.round(runtime * idleShare);
    sessions.push({
      id: `session-${day}-${play}`,
      game_id: game.id,
      device_id: "preview",
      started_at_wall: iso(start),
      ended_at_wall: iso(start + runtime),
      elapsed_monotonic_ms: runtime,
      active_ms: runtime - idle,
      idle_ms: idle,
      runtime_ms: runtime,
      integrity_status: random() < 0.012 ? "suspicious" : random() < 0.01 ? "recovered" : "local",
      closed_cleanly: true,
    });
  }
}

// ?quiet=1 keeps three sessions of one game this year, for a year with little play.
if (params.get("quiet") === "1") {
  const thisYear = new Date(now).getFullYear();
  const kept = sessions
    .filter((session) => new Date(session.started_at_wall).getFullYear() === thisYear && session.game_id === games[3].id)
    .slice(-3);
  sessions.splice(0, sessions.length, ...kept);
}

if (params.get("sidebyside") === "1") {
  const midnight = new Date(now);
  midnight.setHours(0, 0, 0, 0);
  const dayStart = (daysAgo: number) =>
    new Date(midnight.getFullYear(), midnight.getMonth(), midnight.getDate() - daysAgo).getTime();
  const before = sessions.filter((session) => new Date(session.started_at_wall).getTime() < dayStart(3));
  sessions.splice(0, sessions.length, ...before);
  // [days ago, game index, start hour, hours]
  const sideBySide: [number, number, number, number][] = [
    // A launcher left open through three matches, like TFT in the League client.
    [1, 5, 18.95, 2.15],
    [1, 2, 19.03, 0.59],
    [1, 2, 19.62, 0.68],
    [1, 2, 20.43, 0.66],
    // Two separate pairs.
    [2, 3, 13, 2],
    [2, 4, 14, 2],
    [2, 1, 20, 3],
    [2, 2, 21, 1],
    // Past midnight into the next day.
    [2, 0, 23.5, 2],
    // One game left running all day while others come and go.
    [3, 5, 9, 14],
    [3, 0, 11, 2.5],
    [3, 2, 13, 2],
    [3, 4, 17.5, 0.1],
    [3, 1, 19, 1],
    [3, 1, 20.2, 1],
  ];
  for (const [daysAgo, gameIndex, hour, hours] of sideBySide) {
    const start = dayStart(daysAgo) + hour * HOUR_MS;
    const runtime = Math.round(hours * HOUR_MS);
    const idle = Math.round(runtime * 0.1);
    sessions.push({
      id: `session-side-${daysAgo}-${gameIndex}-${hour}`,
      game_id: games[gameIndex].id,
      device_id: "preview",
      started_at_wall: iso(start),
      ended_at_wall: iso(start + runtime),
      elapsed_monotonic_ms: runtime,
      active_ms: runtime - idle,
      idle_ms: idle,
      runtime_ms: runtime,
      integrity_status: "local",
      closed_cleanly: true,
    });
  }
}

// ?midnight=1 fills this week and the end of the last one with sessions that
// run past midnight: one from Sunday into this week's Monday, a pair side by
// side into the next day, one left open for more than a day and one from
// last night into today. Laid out for a day late in the week.
if (params.get("midnight") === "1") {
  const today = new Date(now);
  const monday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - ((today.getDay() + 6) % 7));
  const at = (dayFromMonday: number, hour: number) =>
    new Date(monday.getFullYear(), monday.getMonth(), monday.getDate() + dayFromMonday).getTime() + hour * HOUR_MS;
  const before = sessions.filter((session) => new Date(session.started_at_wall).getTime() < at(-2, 0));
  sessions.splice(0, sessions.length, ...before);
  const yesterday = (today.getDay() + 5) % 7;
  // [day from Monday, game index, start hour, hours]
  const pastMidnight: [number, number, number, number][] = [
    [-2, 3, 15, 2.2],
    [-1, 0, 22.67, 3.17],
    [1, 1, 22, 2.5],
    [1, 2, 23.25, 1.5],
    [2, 5, 19, 30],
    [3, 4, 18, 1],
    [yesterday, 3, 22.67, 3.58],
  ];
  for (const [day, gameIndex, hour, hours] of pastMidnight) {
    const start = at(day, hour);
    if (start >= now) continue;
    const runtime = Math.round(hours * HOUR_MS);
    const idle = Math.round(runtime * (games[gameIndex].title === LEFT_RUNNING ? 0.4 : 0.08));
    sessions.push({
      id: `session-midnight-${day}-${gameIndex}`,
      game_id: games[gameIndex].id,
      device_id: "preview",
      started_at_wall: iso(start),
      ended_at_wall: iso(start + runtime),
      elapsed_monotonic_ms: runtime,
      active_ms: runtime - idle,
      idle_ms: idle,
      runtime_ms: runtime,
      integrity_status: "local",
      closed_cleanly: true,
    });
  }
}

// A recent clock jump, so one card in the grid shows its badge.
const recentJump = sessions.findLast((session) => session.game_id === games[2].id);
if (recentJump) recentJump.integrity_status = "suspicious";

const liveRuntime = 84 * MINUTE_MS + 10 * SECOND_MS;
export const live: Recorded = {
  id: "session-live",
  game_id: games[0].id,
  device_id: "preview",
  started_at_wall: iso(now - liveRuntime),
  ended_at_wall: null,
  elapsed_monotonic_ms: liveRuntime,
  active_ms: Math.round(liveRuntime * 0.87),
  idle_ms: Math.round(liveRuntime * 0.13),
  runtime_ms: liveRuntime,
  integrity_status: "local",
  closed_cleanly: false,
};
// ?away=alone: only the timer for play away runs, nothing on this PC.
export const nothingRunning = scenario === "empty" || scenario === "unplayed" || params.get("away") === "alone";
const played = scenario === "empty" || scenario === "unplayed" ? [] : nothingRunning ? sessions : [live, ...sessions];
export const allSessions = played.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
export const allGames = scenario === "empty" ? [] : games;
