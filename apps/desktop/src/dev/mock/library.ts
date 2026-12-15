// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The sample library: its games and the sessions played over more than a year.

import { ANDROID_LAUNCHER, DAY_MS, HOUR_MS, MINUTE_MS, SECOND_MS, STAND_IN_PLATFORM } from "@/lib/constants";
import { DEMO } from "@/lib/demo";
import { ANY_DEVICE, MAC, PHONE } from "@/lib/platform";
import { capitalize } from "@/lib/words";
import { ASSETS, iso, now, params, scenario } from "@/dev/mock/scenario";
import type { CreateGameInput, Device, Game, GameLink, SameGame, Session, SessionScreenshots } from "@/lib/types";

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

// The last two games are played on a phone in a phone build and with `android=1`.
const phoneGamesFrom = PHONE || params.get("android") === "1" ? 5 : titles.length;

export const games: Game[] = titles.map((title, index) => ({
  id: `game-${index + 1}`,
  title,
  executable_path: index >= phoneGamesFrom ? null : `C:\\Games\\${title}\\${title.replace(/\s/g, "")}.exe`,
  install_folder: index >= phoneGamesFrom ? null : `C:\\Games\\${title}`,
  launcher_source:
    index >= phoneGamesFrom ? ANDROID_LAUNCHER : index < 4 ? "steam" : index === 4 ? "epic" : "folder_scan",
  metadata_json:
    index >= phoneGamesFrom ? JSON.stringify({ launcher_id: `com.madeup.${title.toLowerCase().replace(/[^a-z]/g, "")}` }) : "{}",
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

/** What the core works out of a session: the parts of its record that count elsewhere, what counts and whether it is play. */
type Worked =
  | "counted_runtime_ms"
  | "counted_active_ms"
  | "counted_idle_ms"
  | "set_aside_ms"
  | "set_aside_active_ms"
  | "set_aside_idle_ms"
  | "copy_overlap_ms"
  | "copy_overlap_active_ms"
  | "copy_overlap_idle_ms"
  | "copy_overlap_device"
  | "counts_as_play";

/** A session as stored, before the core works out what counts of it, with the parts that count elsewhere where it has any. */
export type Recorded = Omit<Session, Worked> &
  Partial<
    Pick<
      Session,
      | "set_aside_ms"
      | "set_aside_active_ms"
      | "set_aside_idle_ms"
      | "copy_overlap_ms"
      | "copy_overlap_active_ms"
      | "copy_overlap_idle_ms"
      | "copy_overlap_device"
    >
  >;

/** A session as the core sends it: its record less the parts that count elsewhere counts. */
export function counted(session: Recorded): Session {
  const parts = {
    set_aside_ms: 0,
    set_aside_active_ms: 0,
    set_aside_idle_ms: 0,
    copy_overlap_ms: 0,
    copy_overlap_active_ms: 0,
    copy_overlap_idle_ms: 0,
    ...session,
  };
  const countedMs = parts.record_runtime_ms - parts.set_aside_ms - parts.copy_overlap_ms;
  return {
    ...parts,
    counted_runtime_ms: countedMs,
    counted_active_ms: parts.record_active_ms - parts.set_aside_active_ms - parts.copy_overlap_active_ms,
    counted_idle_ms: parts.record_idle_ms - parts.set_aside_idle_ms - parts.copy_overlap_idle_ms,
    counts_as_play: countedMs > 0 || (!parts.ended_at_wall && parts.copy_overlap_ms === 0),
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
      record_active_ms: runtime - idle,
      record_idle_ms: idle,
      record_runtime_ms: runtime,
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

// The fourth game, set to Playing, waits since the summer, so Home offers
// it to pick up again. Its play of the last months went to the first game.
const LEFT_ALONE_DAYS = 75;
for (const session of sessions) {
  if (session.game_id === games[3].id && Date.parse(session.started_at_wall) >= now - LEFT_ALONE_DAYS * DAY_MS) {
    session.game_id = games[0].id;
  }
}

// The last game came into the journal last month, so the month tells of a
// new game: three evenings of it then, and none of its play before.
{
  const today = new Date(now);
  const lastMonth = new Date(today.getFullYear(), today.getMonth() - 1, 1).getTime();
  const thisMonth = new Date(today.getFullYear(), today.getMonth(), 1).getTime();
  const kept = sessions.filter((session) => session.game_id !== games[6].id || Date.parse(session.started_at_wall) >= lastMonth);
  sessions.splice(0, sessions.length, ...kept);
  // [day of last month, start hour, hours]
  const firstTries: [number, number, number][] = [
    [6, 20.5, 1.2],
    [14, 19.75, 2.6],
    [22, 21, 3.4],
  ];
  for (const [day, hour, hours] of firstTries) {
    const start = new Date(today.getFullYear(), today.getMonth() - 1, day).getTime() + hour * HOUR_MS;
    if (start >= thisMonth) continue;
    const runtime = Math.round(hours * HOUR_MS);
    const idle = Math.round(runtime * 0.07);
    sessions.push({
      id: `session-first-tries-${day}`,
      game_id: games[6].id,
      device_id: "preview",
      started_at_wall: iso(start),
      ended_at_wall: iso(start + runtime),
      elapsed_monotonic_ms: runtime,
      record_active_ms: runtime - idle,
      record_idle_ms: idle,
      record_runtime_ms: runtime,
      integrity_status: "local",
      closed_cleanly: true,
    });
  }
}

// ?began=19 keeps the play from the 19th of last month on, as for a
// Vaultime installed that day.
const began = Number(params.get("began"));
if (began > 0) {
  const today = new Date(now);
  const first = new Date(today.getFullYear(), today.getMonth() - 1, began).getTime();
  const kept = sessions.filter((session) => Date.parse(session.started_at_wall) >= first);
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
      record_active_ms: runtime - idle,
      record_idle_ms: idle,
      record_runtime_ms: runtime,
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
      record_active_ms: runtime - idle,
      record_idle_ms: idle,
      record_runtime_ms: runtime,
      integrity_status: "local",
      closed_cleanly: true,
    });
  }
}

// A recent clock jump, so one card in the grid shows its badge. It began
// just after midnight, today or before one yesterday, and the clock set
// back half an hour puts part of its play on the day before.
const recentJump = sessions.findLast((session) => session.game_id === games[2].id);
if (recentJump) {
  const midnight = new Date(now);
  midnight.setHours(0, 0, 0, 0);
  const start = midnight.getTime() + 10 * MINUTE_MS;
  const began = start + recentJump.record_runtime_ms < now ? start : start - DAY_MS;
  recentJump.integrity_status = "suspicious";
  recentJump.started_at_wall = iso(began);
  recentJump.ended_at_wall = iso(began + recentJump.record_runtime_ms);
}

const liveRuntime = 84 * MINUTE_MS + 10 * SECOND_MS;
// ?live=<n> runs the n-th game, from 1, in place of the first, or on a phone holds back its play.
export const liveGame = games[Number(params.get("live") ?? 1) - 1] ?? games[0];
const live: Recorded = {
  id: "session-live",
  game_id: liveGame.id,
  device_id: "preview",
  started_at_wall: iso(now - liveRuntime),
  ended_at_wall: null,
  elapsed_monotonic_ms: liveRuntime,
  record_active_ms: Math.round(liveRuntime * 0.87),
  record_idle_ms: Math.round(liveRuntime * 0.13),
  record_runtime_ms: liveRuntime,
  integrity_status: "local",
  closed_cleanly: false,
};
// A phone sees no game run, and with ?away=alone only the timer for play away runs.
const nothingRunning = PHONE || scenario === "empty" || scenario === "unplayed" || params.get("away") === "alone";
const played = scenario === "empty" || scenario === "unplayed" ? [] : nothingRunning ? sessions : [live, ...sessions];
export const allSessions = played.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
export const allGames = scenario === "empty" ? [] : games;

export const devices: Device[] = [
  {
    id: "preview",
    platform: MAC ? "macos" : "windows",
    app_version: "0.3.0",
    key_id: null,
    registered_at: iso(now - 400 * DAY_MS),
    name: "Desktop",
    merged_at: null,
  },
];
export let gameLinks: GameLink[] = [];
/** Replaces the links, for the commands, which cannot assign an imported binding. */
export function setGameLinks(links: GameLink[]) {
  gameLinks = links;
}

// A laptop whose backups come in, so Home says up to when its play is here,
// and whose play ?pcs=1 adds below. The demo needs no other PCs, see
// `CAN.meetOtherPcs`.
if (params.get("pcs") === "1" || (!DEMO && scenario !== "empty" && scenario !== "unplayed")) {
  devices.push({
    id: "laptop",
    platform: "windows",
    app_version: "0.3.0",
    key_id: null,
    registered_at: iso(now - 200 * DAY_MS),
    name: "Laptop",
    merged_at: iso(now - 2 * DAY_MS),
  });
}

// ?pcs=1 adds sessions merged from that laptop: some of a game linked to Hades
// II here, one game that came along on its own, and one that failed its check.
if (params.get("pcs") === "1") {
  games.push({
    id: "laptop-sun-haven",
    title: "Sun Haven",
    executable_path: "D:\\Games\\Sun Haven\\Sun Haven.exe",
    install_folder: "D:\\Games\\Sun Haven",
    launcher_source: "steam",
    metadata_json: "{}",
    is_hidden: false,
    created_at: iso(now - 30 * DAY_MS),
    updated_at: iso(now - 30 * DAY_MS),
    origin_device_id: "laptop",
  });
  gameLinks = [
    {
      game_id: "laptop-hades",
      title: "Hades II",
      origin_device_id: "laptop",
      linked_game_id: "game-2",
      launcher_source: "steam",
      executable_path: "D:\\Games\\Hades II\\Hades2.exe",
      install_folder: "D:\\Games\\Hades II",
    },
  ];
  const laptopPlay = (daysAgo: number, hour: number, minutes: number, gameId: string, status = "local") => {
    const start = now - daysAgo * DAY_MS - (now % DAY_MS) + hour * HOUR_MS;
    allSessions.push({
      id: `laptop-${daysAgo}-${hour}`,
      game_id: gameId,
      device_id: "laptop",
      started_at_wall: iso(start),
      ended_at_wall: iso(start + minutes * MINUTE_MS),
      elapsed_monotonic_ms: minutes * MINUTE_MS,
      record_active_ms: Math.round(minutes * MINUTE_MS * 0.9),
      record_idle_ms: Math.round(minutes * MINUTE_MS * 0.1),
      record_runtime_ms: minutes * MINUTE_MS,
      integrity_status: status,
      closed_cleanly: true,
    });
  };
  laptopPlay(2, 21, 75, "game-2");
  // A stretch of it this PC recorded too, which counts in this PC's copy.
  Object.assign(allSessions[allSessions.length - 1], {
    copy_overlap_ms: 25 * MINUTE_MS,
    copy_overlap_active_ms: 25 * MINUTE_MS,
    copy_overlap_device: "preview",
  });
  laptopPlay(3, 22, 50, "laptop-sun-haven");
  laptopPlay(5, 20, 95, "laptop-sun-haven", "suspicious");
  allSessions.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
}

// A game and a PC whose sessions came in a backup without their records,
// which the core keeps under stand-ins. The pictures of the store and the
// README leave them out with ?standin=0.
if (!DEMO && scenario !== "empty" && scenario !== "unplayed" && params.get("standin") !== "0") {
  devices.push({
    id: "stand-in-pc",
    platform: STAND_IN_PLATFORM,
    app_version: "",
    key_id: null,
    registered_at: iso(now - 60 * DAY_MS),
    // The name the core gives a stand-in.
    name: `${capitalize(ANY_DEVICE)} not in the backup`,
    merged_at: iso(now - 60 * DAY_MS),
  });
  games.push({
    id: "stand-in",
    title: "Game not in the backup",
    executable_path: null,
    install_folder: null,
    launcher_source: null,
    metadata_json: JSON.stringify({ stand_in: true }),
    is_hidden: false,
    created_at: iso(now - 60 * DAY_MS),
    updated_at: iso(now - 60 * DAY_MS),
    origin_device_id: "stand-in-pc",
  });
  for (const [daysAgo, minutes] of [
    [72, 55],
    [70, 40],
  ]) {
    const start = now - daysAgo * DAY_MS - (now % DAY_MS) + 20 * HOUR_MS;
    allSessions.push({
      id: `stand-in-${daysAgo}`,
      game_id: "stand-in",
      device_id: "stand-in-pc",
      started_at_wall: iso(start),
      ended_at_wall: iso(start + minutes * MINUTE_MS),
      elapsed_monotonic_ms: minutes * MINUTE_MS,
      record_active_ms: minutes * MINUTE_MS,
      record_idle_ms: 0,
      record_runtime_ms: minutes * MINUTE_MS,
      integrity_status: "local",
      closed_cleanly: true,
    });
  }
  allSessions.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
}

// The fourth game is installed through GOG as well and linked to its Steam
// copy, so its page lists both installs and some sessions came through GOG.
if (scenario !== "empty") {
  const steamCopy = games[3];
  const gogFolder = `C:\\GOG Games\\${steamCopy.title}`;
  const gogCopy: Game = {
    ...steamCopy,
    id: `${steamCopy.id}-gog`,
    executable_path: `${gogFolder}\\${steamCopy.title.replace(/\s/g, "")}.exe`,
    install_folder: gogFolder,
    launcher_source: "gog",
  };
  games.push(gogCopy);
  gameLinks.push({
    game_id: gogCopy.id,
    title: gogCopy.title,
    origin_device_id: null,
    linked_game_id: steamCopy.id,
    launcher_source: gogCopy.launcher_source,
    executable_path: gogCopy.executable_path,
    install_folder: gogCopy.install_folder,
  });
  allSessions
    .filter((session) => session.game_id === steamCopy.id)
    .forEach((session, index) => {
      if (index % 3 === 0) session.game_id = gogCopy.id;
    });
  // A line of each note: time counted with another copy, here the Steam
  // install that ran at the same time, and time set aside beside other play.
  const shared = allSessions.find((session) => session.game_id === gogCopy.id && session.ended_at_wall);
  if (shared) {
    const sharedMs = Math.min(20 * MINUTE_MS, Math.floor(shared.record_active_ms / 2));
    Object.assign(shared, { copy_overlap_ms: sharedMs, copy_overlap_active_ms: sharedMs });
  }
  const besideOther = allSessions.find(
    (session) =>
      session.game_id === games[1].id && session.ended_at_wall && session.record_active_ms > HOUR_MS,
  );
  if (besideOther) Object.assign(besideOther, { set_aside_ms: 15 * MINUTE_MS, set_aside_active_ms: 15 * MINUTE_MS });
}

/** Copies of a phone's play that count nothing, by the line they fold into, as `list_sessions` sends them. */
export const foldedCopies: Record<string, string[]> = {};

/** Of a line and the copies folded into it, each a correction wrote of another of them, with the session it corrects. */
export const correctedCopies: Record<string, string> = {};

// ?copies=1 adds a phone whose play of the last game yesterday evening was
// read again after a restore, so its second read folds into the line of
// the first, with the note left on it. The evening before, a restore left
// its read open and the player cut it short, which wrote a copy of its
// play that counts in its place.
if (params.get("copies") === "1" && scenario !== "empty" && scenario !== "unplayed") {
  devices.push({
    id: "pixel",
    platform: "android",
    app_version: "0.9.0",
    key_id: null,
    registered_at: iso(now - 40 * DAY_MS),
    name: "Pixel 9",
    merged_at: iso(now - 3 * HOUR_MS),
  });
  const start = now - DAY_MS - (now % DAY_MS) + 19.5 * HOUR_MS;
  const read = (id: string, minutes: number, daysBefore = 0): Recorded => ({
    id,
    game_id: games[6].id,
    device_id: "pixel",
    started_at_wall: iso(start - daysBefore * DAY_MS),
    ended_at_wall: iso(start - daysBefore * DAY_MS + minutes * MINUTE_MS),
    elapsed_monotonic_ms: minutes * MINUTE_MS,
    record_active_ms: minutes * MINUTE_MS,
    record_idle_ms: 0,
    record_runtime_ms: minutes * MINUTE_MS,
    integrity_status: "local",
    closed_cleanly: true,
  });
  const line = read("pixel-read", 64);
  // All of its time counts in the first read, which holds more of it.
  const again = { ...read("pixel-read-again", 58), copy_overlap_ms: 58 * MINUTE_MS, copy_overlap_active_ms: 58 * MINUTE_MS };
  const first = { ...read("pixel-first-read", 50, 1), copy_overlap_ms: 50 * MINUTE_MS, copy_overlap_active_ms: 50 * MINUTE_MS };
  const corrected = { ...read("pixel-corrected", 35, 1), integrity_status: "edited" };
  allSessions.push(line, again, first, corrected);
  allSessions.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
  foldedCopies[line.id] = [again.id];
  foldedCopies[corrected.id] = [first.id];
  correctedCopies[corrected.id] = first.id;
}

/** Made-up screenshots of Velvet Static, for its newest finished session among those asked about. */
const MOCK_SCREENSHOTS = ["velvetstatic-market.jpg", "velvetstatic-rooftop.jpg", "velvetstatic-club.jpg"];

export function mockScreenshots(sessionIds: string[]): SessionScreenshots[] {
  if (scenario !== "fictional") return [];
  const asked = new Set(sessionIds);
  const [newest] = shownSessions().filter(
    (session) => asked.has(session.id) && session.ended_at_wall && session.game_id === games[0].id,
  );
  if (!newest?.ended_at_wall) return [];
  const start = Date.parse(newest.started_at_wall);
  const span = Date.parse(newest.ended_at_wall) - start;
  const shots = MOCK_SCREENSHOTS.map((file, index) => ({
    app_id: "1000001",
    file,
    taken_at_ms: start + Math.round((span * (index + 1)) / (MOCK_SCREENSHOTS.length + 1)),
    width: 1280,
    height: 720,
    thumbnail: `${ASSETS}shots/${file}`,
  }));
  return [{ session_id: newest.id, total: shots.length, shots }];
}

/** Sessions as the core lists them: a linked game's as the game it counts as. */
export function shownSessions(): Session[] {
  return allSessions.map((session) => {
    const linked = gameLinks.find((link) => link.game_id === session.game_id)?.linked_game_id;
    return counted(linked ? { ...session, game_id: linked, recorded_game_id: session.game_id } : session);
  });
}

/** A game added by hand or from Discover, kept until a reload. */
export function addGame(input: CreateGameInput): Game {
  const game: Game = {
    id: `added-${allGames.length + 1}`,
    title: input.title,
    executable_path: input.executable_path ?? null,
    install_folder: input.install_folder ?? null,
    launcher_source: input.launcher_source ?? null,
    metadata_json: "{}",
    is_hidden: false,
    created_at: iso(Date.now()),
    updated_at: iso(Date.now()),
    origin_device_id: null,
  };
  allGames.push(game);
  return game;
}

/** How far the clock was set back in each Suspicious session, past what keeps a session Local. */
export const SET_BACK_MS = 30 * MINUTE_MS + 3 * SECOND_MS;
/** How long such a session ran on after its clock was set back, which had shown its end before. */
const AFTER_SET_BACK_MS = 10 * MINUTE_MS;

/**
 * What a session keeps when it ends at `endedAt`, its times shared out
 * evenly over its span, at the clock offset `offsetMs` where its clock
 * showed that time twice, else the later one.
 */
export function trimmed(sessionId: string, endedAt: string, offsetMs: number | null = null) {
  const session = sessionsNow().find((each) => each.id === sessionId);
  if (!session) return { runtime_ms: 0, active_ms: 0, idle_ms: 0, shown: [] };
  const start = new Date(session.started_at_wall).getTime();
  const end = session.ended_at_wall ? new Date(session.ended_at_wall).getTime() : Date.now();
  // A Suspicious session's clock ran past its end and was set back, so it
  // showed its last minutes twice.
  const back = session.integrity_status === "suspicious" ? SET_BACK_MS : 0;
  const stepAt = end - AFTER_SET_BACK_MS + back;
  const shown =
    back === 0
      ? [{ from: iso(start), to: iso(end), offset_ms: 0 }]
      : [
          { from: iso(start), to: iso(stepAt), offset_ms: 0 },
          { from: iso(stepAt - back), to: iso(end), offset_ms: -back },
        ];
  const cut = new Date(endedAt).getTime();
  const showing = shown.findLast(({ from, to }) => cut >= Date.parse(from) && cut <= Date.parse(to));
  const offset = offsetMs ?? showing?.offset_ms ?? 0;
  // The time the session ran up to the cut, of all it ran.
  const whole = end - start + back;
  const share = whole > 0 ? Math.min(1, Math.max(0, (cut - start - offset) / whole)) : 1;
  return {
    runtime_ms: Math.round(session.record_runtime_ms * share),
    active_ms: Math.round(session.record_active_ms * share),
    idle_ms: Math.round(session.record_idle_ms * share),
    shown,
  };
}

/** Every session, the running ones counted on to the moment asked. */
export function sessionsNow(): Session[] {
  const ticking = new Map(runningNow().map((session) => [session.id, session]));
  return shownSessions().map((session) => ticking.get(session.id) ?? session);
}

export const running = nothingRunning ? [] : [live];

/** The running sessions, counted on like a running game, so every poll brings new values as in the app. */
export function runningNow(): Session[] {
  const ran = Date.now() - now;
  return running.map((session) =>
    counted({
      ...session,
      elapsed_monotonic_ms: session.elapsed_monotonic_ms + ran,
      record_runtime_ms: session.record_runtime_ms + ran,
      record_active_ms: session.record_active_ms + ran,
    }),
  );
}

/** A result of the discovery scan, for the discover dialog. */
export function discovered(title: string, path: string, source: string, alreadyAdded = false, sameGame: SameGame | null = null) {
  const installFolder = source === "folder_scan" ? null : path.slice(0, path.lastIndexOf("/"));
  return {
    title,
    executable_path: path,
    install_folder: installFolder,
    source,
    source_id: null,
    already_added: alreadyAdded,
    same_game: sameGame,
  };
}

/** Games the first look found, offered once with ?autodiscover=1, or added by a later look with ?autodiscover=added. */
export const autoDiscover = params.get("autodiscover");
export const foundAtStart = [
  discovered("Alan Wake 2", "C:/Epic Games/AlanWake2/AlanWake2.exe", "epic"),
  discovered("Diablo IV", "D:/BlizzardLibrary/Diablo IV/Diablo IV.exe", "battlenet"),
  discovered("Slay the Spire 2", "C:/Steam/steamapps/common/Slay the Spire 2/SlayTheSpire2.exe", "steam"),
];

/** Steam software the first look found, which the offer leaves unpicked as it may be no game. */
export const softwareAtStart = [
  discovered("Wallpaper Engine", "C:/Steam/steamapps/common/wallpaper_engine/wallpaper32.exe", "steam"),
];

/**
 * The games a later look added, in the library already: the first look's
 * finds, the Steam one played for 40 minutes since, and an Epic copy of the
 * fifth game, which may count as it.
 */
export const addedAtStart =
  autoDiscover === "added"
    ? [
        ...foundAtStart,
        discovered(games[4].title, `C:/Epic Games/${games[4].title}/Game.exe`, "epic", false, {
          game_id: games[4].id,
          title: games[4].title,
          launcher_source: games[4].launcher_source,
        }),
      ].map((found, index) => {
        const game = addGame({
          title: found.title,
          executable_path: found.executable_path,
          install_folder: found.install_folder,
          launcher_source: found.source,
        });
        return {
          game_id: game.id,
          title: found.title,
          executable_path: found.executable_path,
          source: found.source,
          same_game: found.same_game,
          // The Steam one was played since.
          sessions: index === 2 ? 1 : 0,
          installs_going: 0,
          linked_elsewhere: 0,
        };
      })
    : [];
if (addedAtStart.length > 0) {
  const start = now - 2 * HOUR_MS;
  const played = 40 * MINUTE_MS;
  allSessions.push({
    id: "added-play",
    game_id: addedAtStart[2].game_id,
    device_id: "preview",
    started_at_wall: iso(start),
    ended_at_wall: iso(start + played),
    elapsed_monotonic_ms: played,
    record_active_ms: played,
    record_idle_ms: 0,
    record_runtime_ms: played,
    integrity_status: "local",
    closed_cleanly: true,
  });
  allSessions.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
}

/**
 * The revision of the sample library, which moves when a session starts or
 * ends. Pages reload after their own changes.
 */
let revision = 0;
let runningKey = "";
export function libraryRevision(): number {
  const key = runningNow()
    .map((session) => session.id)
    .sort()
    .join(",");
  if (key !== runningKey) {
    runningKey = key;
    revision += 1;
  }
  return revision;
}
