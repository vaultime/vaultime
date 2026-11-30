// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Sample data for previewing the UI in a plain browser, without the Rust core.
// Only loaded when VITE_MOCK_IPC=1, never in real builds. Add ?mock=empty to
// the URL for a fresh install, ?mock=unplayed for games without sessions or
// ?mock=covers for artwork. Covers are not in the repo, copy portrait images
// to dist-mock/covers/<n>.jpg (n = 1 to 7) after building to see them.
// ?mock=fictional names the games after made-up ones, for the screenshots in
// the README and on the website. Copy assets/mock-covers to dist-mock/covers
// after building for their covers, and assets/mock-screenshots to
// dist-mock/shots for the Steam screenshots of a Velvet Static session.
// ?palette=1 opens the command palette. ?hidden=1 hides Celeste from the
// library. ?cloud=1 signs in to a fake cloud
// account, and ?password=open|wrong|short|mismatch|ok drives the change
// password dialog on the cloud page. Signed out, ?signin=empty|wrong|ok and
// ?signup=empty|short|closed|code|wrongcode|ok fill and send the forms of the
// cloud page, code and wrongcode on a server that asks for a sign-up code.
// ?server=1 remembers the mock server, so a signed out page connects to it,
// and ?server=missing makes every address fail its check.
// ?cover=add|adjust opens the cover crop dialog on a game page. ?sidebyside=1
// fills the three days before today with games that ran side by side.
// ?midnight=1 fills the week with sessions that run past midnight.
// ?update=1 offers a new version. ?ignored=1 lists an ignored program.
// ?posters=1 draws a poster for every game, for screenshots of the README.
// /stats?share=1 opens the year card, ?shareformat=square|story picks a
// format and ?sharegames=0 leaves titles and covers off. ?quiet=1 leaves a
// year with little play.
// ?autodiscover=1 offers games the look at start found since last time, and
// ?autodiscover=first as on the first look. They come once, as in the app.
// The fourth game has a GOG install linked to it, and ?discover=1&scan=1&same=1
// shows a discovered Xbox copy of it marked as the same game.
// ?loadfail=1 fails to load the library, as the core reports it.
// ?offline=1 leaves the cloud server out of reach. ?cloud=off turns cloud
// backup off, so the Cloud page leaves the menu, and ?cloudfresh=1 leaves the
// switch unset, as on a PC from before it.
// ?takeover=1 makes this PC a fresh install, so restoring the Laptop's backup,
// a local one or one in the cloud, asks whether this PC is the Laptop set up again.
// ?frame=<radius> draws the window's border, which Windows 11 paints in the
// accent of the page, with corners of that radius, for the screenshots.
// The demo on the website (VITE_DEMO=1) shows one fixed state, whatever its
// address says, draws the border and answers nothing that would reach the
// system or the internet.

import { mockIPC } from "@tauri-apps/api/mocks";
import { DAY_MS, DEVICE_NAME_MAX_CHARS, FOLDER_MATCH_LAUNCHERS, HOUR_MS, MINUTE_MS, SECOND_MS } from "@/lib/constants";
import { fillView, toCrop } from "@/lib/crop";
import { DEMO } from "@/lib/demo";
import { artOfImage } from "@/dev/mock-art";
import {
  estimateGameTotals,
  estimateLauncherTimes,
  estimateJournalWeek,
  estimatePlayedToday,
  estimateRecentPlay,
  estimateAllTimePlay,
  estimateYearPlay,
} from "@/test/play-estimates";
import { estimatePlayTotals } from "@/test/play-totals";
import type {
  ArtworkSource,
  CloudAuthSession,
  CloudBackupRecord,
  CloudPc,
  CreateGameInput,
  DiscoveredGame,
  FolderPc,
  AwayTimer,
  CloudDevice,
  CropRect,
  Device,
  EarlierPlaytime,
  Game,
  GameAssetView,
  GameLink,
  GameStatusChange,
  IgnoredProgram,
  LocalBackupSummary,
  MergePreview,
  PlayBucket,
  SameGame,
  Session,
  SessionEvent,
  SessionScreenshots,
  SteamPlaytimePreview,
  ThisPc,
  UpdateGameInput,
  WindowSizeChoice,
  WindowSizeState,
} from "@/lib/types";

const now = Date.now();
const iso = (ms: number) => new Date(ms).toISOString();

/** The state of the demo: the made-up games, the bluish ground, no cloud. */
const DEMO_STATE = "mock=fictional&ground=midnight&cloud=off";
/** Corners of the demo's border, those of its frame on the website and of the screenshots. */
const DEMO_FRAME_RADIUS_PX = 12;
/** Commands the demo answers with nothing besides every plugin's, as they would reach the system. */
const LEFT_OUT_OF_DEMO = new Set([
  "open_artwork_file",
  "export_sessions",
  "save_share_image",
  "export_local_backup",
  "import_local_backup",
  "upload_remote_backup",
  "restore_remote_backup",
  "restore_sync_backup",
  "set_sync_folder",
  "check_cloud_server",
  "cloud_request",
  "set_window_size",
]);
/** Where the covers and screenshots are served, beside the page. */
const ASSETS = import.meta.env.BASE_URL;

const params = new URLSearchParams(DEMO ? DEMO_STATE : window.location.search);

if (DEMO) {
  // In a frame of the same site, scrolling an element into view scrolls the
  // website around it as well, so the demo scrolls only its own panels.
  Element.prototype.scrollIntoView = function scrollWithinDemo(this: Element, arg?: boolean | ScrollIntoViewOptions) {
    const options: ScrollIntoViewOptions = typeof arg === "object" ? arg : { block: arg === false ? "end" : "start" };
    let panel = this.parentElement;
    while (panel && !(panel.scrollHeight > panel.clientHeight && /auto|scroll/.test(getComputedStyle(panel).overflowY))) {
      panel = panel.parentElement;
    }
    const box = this.getBoundingClientRect();
    const view = panel?.getBoundingClientRect() ?? { top: 0, bottom: window.innerHeight, height: window.innerHeight };
    const offsets: Record<ScrollLogicalPosition, number> = {
      start: box.top - view.top,
      center: box.top - view.top - (view.height - box.height) / 2,
      end: box.bottom - view.bottom,
      nearest: box.top < view.top ? box.top - view.top : box.bottom > view.bottom ? box.bottom - view.bottom : 0,
    };
    const top = offsets[options.block ?? "start"];
    (panel ?? window).scrollBy({ top, behavior: options.behavior ?? "auto" });
  };
}
const scenario = params.get("mock");
const signedIn = params.get("cloud") === "1" || params.has("password");
/** The server of the last sign-in, which the forms of ?signin and ?signup need. */
let cloudServerSetting: string | null = ["server", "signin", "signup"].some((key) => params.has(key))
  ? "https://vaultime.example.com"
  : null;
let cloudBackupSetting: string | null = params.has("cloudfresh") ? null : params.get("cloud") === "off" ? "false" : "true";
const takeoverPreview = params.get("takeover") === "1";

const MADE_UP_TITLES = ["Velvet Static", "Kessler Line", "Wild Ante", "Moss & Marrow", "Sundown Rally", "Lanternbrook", "Mournhollow"];
// The demo shows the made-up games only.
const titles = DEMO
  ? MADE_UP_TITLES
  : scenario === "covers"
    ? ["Balatro", "Hades II", "Slay the Spire 2", "Ghost of Tsushima Director's Cut", "Sun Haven", "Counter-Strike 2", "Crab Champions"]
    : scenario === "fictional"
      ? MADE_UP_TITLES
      : ["Elden Ring", "Hades II", "Balatro", "Hollow Knight", "Celeste", "Stardew Valley", "Outer Wilds"];
const coverFiles = scenario === "covers" || scenario === "fictional";

const games: Game[] = titles.map((title, index) => ({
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
const coverFiles_ = new Map(
  games.map((game, index) => [
    game.id,
    scenario === "fictional" ? `${game.title.toLowerCase().replace(/[^a-z]/g, "")}.jpg` : `${index + 1}.jpg`,
  ]),
);

/** A session as stored, before the core works out what counts of it. */
type Recorded = Omit<
  Session,
  "counted_runtime_ms" | "counted_active_ms" | "counted_idle_ms" | "set_aside_ms" | "set_aside_active_ms" | "set_aside_idle_ms"
>;

/** A session as the core sends it. Nothing steps aside here, so all of it counts. */
function counted(session: Recorded): Session {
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
const live: Recorded = {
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
const nothingRunning = scenario === "empty" || scenario === "unplayed" || params.get("away") === "alone";
const played = scenario === "empty" || scenario === "unplayed" ? [] : nothingRunning ? sessions : [live, ...sessions];
const allSessions = played.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
const allGames = scenario === "empty" ? [] : games;

let syncFolder: string | null = params.has("sync") ? "D:\\Dropbox\\Vaultime" : null;
let awayTimer: AwayTimer | null = params.has("away")
  ? { game_id: games[1].id, started_at: iso(Date.now() - 42 * MINUTE_MS) }
  : null;
let syncPcs: FolderPc[] = [
  {
    device_id: "preview",
    name: "Desktop",
    backup_id: "0b6f6c2e-7a1d-4d43-8e0f-3b1f2a9c4d10",
    backup_created_at: iso(now - 2 * 60 * 60 * 1000),
    sessions_count: 1204,
    this_pc: true,
    merged_before: false,
    newer: true,
  },
  {
    device_id: "laptop",
    name: "Laptop",
    backup_id: "5b2f1d7e-3c4a-4e8b-9d6f-1a2b3c4d5e6f",
    backup_created_at: iso(now - 9 * 60 * 60 * 1000),
    sessions_count: 214,
    this_pc: false,
    merged_before: true,
    // Its newer backup is the one that waits with ?waiting=1.
    newer: params.has("waiting"),
  },
  {
    device_id: "deck",
    name: "Steam Deck",
    backup_id: "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d",
    backup_created_at: iso(now - 26 * 60 * 60 * 1000),
    sessions_count: 63,
    this_pc: false,
    merged_before: false,
    newer: true,
  },
];

/** The newest cloud backups of the other PCs: the laptop merged before, the Steam Deck not yet. */
let cloudPcs: CloudPc[] = [
  {
    device_id: "laptop",
    name: "Laptop",
    backup_id: "6f0d3c2a-1b4e-4d8a-9c55-0a1b2c3d4e5f",
    backup_created_at: iso(now - 9 * 60 * 60 * 1000),
    sessions_count: 214,
    merged_before: true,
    newer: params.has("waiting"),
  },
  {
    device_id: "deck",
    name: "Steam Deck",
    backup_id: "7a1e4d3b-2c5f-4e9b-8d66-1b2c3d4e5f60",
    backup_created_at: iso(now - 26 * 60 * 60 * 1000),
    sessions_count: 37,
    merged_before: false,
    newer: true,
  },
];

const devices: Device[] = [
  {
    id: "preview",
    platform: "windows",
    app_version: "0.3.0",
    key_id: null,
    registered_at: iso(now - 400 * DAY_MS),
    name: "Desktop",
    merged_at: null,
  },
];
let gameLinks: GameLink[] = [];
// ?pcs=1 adds sessions merged from a laptop: some of a game linked to Hades II
// here, one game that came along on its own, and one that failed its check.
if (params.get("pcs") === "1") {
  devices.push({
    id: "laptop",
    platform: "windows",
    app_version: "0.3.0",
    key_id: null,
    registered_at: iso(now - 200 * DAY_MS),
    name: "Laptop",
    merged_at: iso(now - 2 * DAY_MS),
  });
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
      active_ms: Math.round(minutes * MINUTE_MS * 0.9),
      idle_ms: Math.round(minutes * MINUTE_MS * 0.1),
      runtime_ms: minutes * MINUTE_MS,
      integrity_status: status,
      closed_cleanly: true,
    });
  };
  laptopPlay(2, 21, 75, "game-2");
  laptopPlay(3, 22, 50, "laptop-sun-haven");
  laptopPlay(5, 20, 95, "laptop-sun-haven", "suspicious");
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
}

/** Made-up screenshots of Velvet Static, for its newest finished session among those asked about. */
const MOCK_SCREENSHOTS = ["velvetstatic-market.jpg", "velvetstatic-rooftop.jpg", "velvetstatic-club.jpg"];

function mockScreenshots(sessionIds: string[]): SessionScreenshots[] {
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
function shownSessions(): Session[] {
  return allSessions.map((session) => {
    const linked = gameLinks.find((link) => link.game_id === session.game_id)?.linked_game_id;
    return counted(linked ? { ...session, game_id: linked, recorded_game_id: session.game_id } : session);
  });
}

/** A game added by hand or from Discover, kept until a reload. */
function addGame(input: CreateGameInput): Game {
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

/** What a session keeps when it ends at `endedAt`, its times shared out evenly over its span. */
function trimmed(sessionId: string, endedAt: string) {
  const session = sessionsNow().find((each) => each.id === sessionId);
  if (!session) return { runtime_ms: 0, active_ms: 0, idle_ms: 0 };
  const start = new Date(session.started_at_wall).getTime();
  const end = session.ended_at_wall ? new Date(session.ended_at_wall).getTime() : Date.now();
  const share = end > start ? Math.min(1, Math.max(0, (new Date(endedAt).getTime() - start) / (end - start))) : 1;
  return {
    runtime_ms: Math.round(session.runtime_ms * share),
    active_ms: Math.round(session.active_ms * share),
    idle_ms: Math.round(session.idle_ms * share),
  };
}

/** Every session, the running ones counted on to the moment asked. */
function sessionsNow(): Session[] {
  const ticking = new Map(runningNow().map((session) => [session.id, session]));
  return shownSessions().map((session) => ticking.get(session.id) ?? session);
}

const mergePreview: MergePreview = {
  backup_path: "D:\\Backups\\Laptop\\vaultime-backup-20261003T120000Z",
  backup_created_at: iso(now - 3 * HOUR_MS),
  device_id: "laptop",
  device_name: "Laptop",
  new_sessions: 14,
  grown_sessions: 1,
  already_here: 37,
  newer_here: 0,
  removed_here: 0,
  running_there: 1,
  failing: 1,
  unknown_keys: false,
  first_merge: true,
  vouched_now: 0,
  own_failing: 0,
  overlapping_manual: 1,
  conflicts: [],
  games: [
    {
      game_id: "laptop-celeste",
      title: "Celeste",
      launcher_source: "steam",
      sessions: 6,
      runtime_ms: 7 * HOUR_MS,
      suggested_game_id: "game-5",
      suggested_because: "launcher",
      counts_as: null,
      counts_as_title: null,
    },
    {
      game_id: "laptop-celeste-gog",
      title: "Celeste",
      launcher_source: "gog",
      sessions: 2,
      runtime_ms: 2 * HOUR_MS,
      suggested_game_id: null,
      suggested_because: null,
      counts_as: "laptop-celeste",
      counts_as_title: "Celeste",
    },
    {
      game_id: "laptop-tunic",
      title: "TUNIC",
      launcher_source: null,
      sessions: 3,
      runtime_ms: 4 * HOUR_MS,
      suggested_game_id: null,
      suggested_because: null,
      counts_as: null,
      counts_as_title: null,
    },
  ],
};

// Steam's own count for three games. Balatro ran less on Steam than Vaultime
// tracked, so it adds nothing.
const trackedMs = (gameId: string) =>
  allSessions.filter((session) => session.game_id === gameId).reduce((sum, session) => sum + session.runtime_ms, 0);
const steamPreview: SteamPlaytimePreview = {
  found: true,
  account: "Player",
  games: [
    { gameId: "game-1", minutes: 38_000 },
    { gameId: "game-2", minutes: 16_500 },
    { gameId: "game-3", minutes: 900 },
  ]
    .map(({ gameId, minutes }) => {
      const tracked = trackedMs(gameId);
      return {
        game_id: gameId,
        title: games.find((game) => game.id === gameId)?.title ?? "",
        launcher_minutes: minutes,
        tracked_before_ms: tracked,
        earlier_ms: Math.max(0, minutes * MINUTE_MS - tracked),
        last_played_at: iso(now - 400 * DAY_MS),
      };
    })
    .sort((a, b) => b.earlier_ms - a.earlier_ms),
};
const toEarlier = (candidate: SteamPlaytimePreview["games"][number]): EarlierPlaytime => ({
  ...candidate,
  source: "steam",
  imported_at: iso(now - 2 * DAY_MS),
});
// Statuses and a note, so the journal and the library show them.
let statusChanges: GameStatusChange[] =
  scenario === "empty"
    ? []
    : [
        { id: "status-1", game_id: "game-5", status: "backlog", changed_at: iso(now - 30 * DAY_MS) },
        { id: "status-2", game_id: "game-6", status: "playing", changed_at: iso(now - 20 * DAY_MS) },
        { id: "status-3", game_id: "game-2", status: "finished", changed_at: iso(now - DAY_MS - 3 * HOUR_MS) },
        { id: "status-4", game_id: "game-7", status: "dropped", changed_at: iso(now - 9 * DAY_MS) },
      ];
const newestPlayed = allSessions.find((session) => session.ended_at_wall);
const NOTE = scenario === "fictional" ? "Through the club without tripping one alarm." : "Beat the boss on the third try.";
const sessionNotes: Record<string, string> = newestPlayed ? { [newestPlayed.id]: NOTE } : {};

let earlierPlaytime: EarlierPlaytime[] = params.get("earlier") === "1" ? steamPreview.games.map(toEarlier) : [];

// Flagged and recovered sessions explain themselves, and one skipped a sleep.
const events: SessionEvent[] = allSessions.flatMap((session, index) => {
  const event = (type: string, payload: Record<string, unknown>): SessionEvent => ({
    id: `${session.id}-${type}`,
    session_id: session.id,
    sequence: 2,
    event_type: type,
    event_time_wall: session.started_at_wall,
    event_time_monotonic: null,
    payload_json: JSON.stringify(payload),
    hash_prev: "preview",
    hash_self: "preview",
    signature: null,
  });
  if (session.integrity_status === "suspicious") return [event("integrity_flagged", { reason: "wall_clock_step_mismatch" })];
  if (session.integrity_status === "recovered") return [event("recovered", { reason: "startup_orphan_cleanup" })];
  if (index === 3) return [event("tracking_gap", { wall_gap_ms: 2 * HOUR_MS + 14 * MINUTE_MS })];
  return [];
});

/** A correction as the core writes it: the event keeps the old times and the reason. */
function correct(session: Recorded, timing: Pick<Session, "ended_at_wall" | "runtime_ms" | "active_ms" | "idle_ms">, reason: string) {
  events.push({
    id: `${session.id}-corrected-${events.length}`,
    session_id: session.id,
    sequence: 3,
    event_type: "corrected",
    event_time_wall: new Date().toISOString(),
    event_time_monotonic: null,
    payload_json: JSON.stringify({
      reason,
      runtime_ms: timing.runtime_ms,
      previous: { ended_at_wall: session.ended_at_wall, runtime_ms: session.runtime_ms },
    }),
    hash_prev: "preview",
    hash_self: "preview",
    signature: null,
  });
  Object.assign(session, timing, {
    elapsed_monotonic_ms: timing.runtime_ms,
    integrity_status: session.integrity_status === "suspicious" ? "suspicious" : "edited",
  });
  return counted(session);
}

function addManual(gameId: string, startedAt: string, runtimeMs: number, reason: string, launcher: string | null = null): Session {
  const start = new Date(startedAt).getTime();
  const session: Recorded = {
    id: `session-manual-${start}`,
    game_id: gameId,
    device_id: "preview",
    started_at_wall: iso(start),
    ended_at_wall: iso(start + runtimeMs),
    elapsed_monotonic_ms: runtimeMs,
    active_ms: runtimeMs,
    idle_ms: 0,
    runtime_ms: runtimeMs,
    integrity_status: "manual",
    closed_cleanly: true,
  };
  allSessions.push(session);
  allSessions.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
  events.push({
    id: `${session.id}-added`,
    session_id: session.id,
    sequence: 1,
    event_type: "added_manually",
    event_time_wall: session.ended_at_wall ?? session.started_at_wall,
    event_time_monotonic: null,
    payload_json: JSON.stringify({
      reason,
      started_at_wall: session.started_at_wall,
      ended_at_wall: session.ended_at_wall,
      launcher,
    }),
    hash_prev: null,
    hash_self: "preview",
    signature: null,
  });
  return counted(session);
}

// One session cut short and one added by hand, so both labels show.
const leftRunning = allSessions.find(
  (session) => session.ended_at_wall && session.integrity_status === "local" && session.runtime_ms > 3 * HOUR_MS,
);
if (leftRunning?.ended_at_wall) {
  const end = new Date(leftRunning.ended_at_wall).getTime() - HOUR_MS;
  correct(
    leftRunning,
    {
      ended_at_wall: iso(end),
      runtime_ms: leftRunning.runtime_ms - HOUR_MS,
      active_ms: leftRunning.active_ms - Math.max(0, HOUR_MS - leftRunning.idle_ms),
      idle_ms: Math.max(0, leftRunning.idle_ms - HOUR_MS),
    },
    "Left it running while I cooked",
  );
}
if (scenario !== "empty" && scenario !== "unplayed") {
  addManual(games[1].id, iso(now - 2 * DAY_MS - 5 * HOUR_MS), 95 * MINUTE_MS, "On the Steam Deck");
}
const running = nothingRunning ? [] : [live];

/** The running sessions, counted on like a running game, so every poll brings new values as in the app. */
function runningNow(): Session[] {
  const ran = Date.now() - now;
  return running.map((session) =>
    counted({
      ...session,
      elapsed_monotonic_ms: session.elapsed_monotonic_ms + ran,
      runtime_ms: session.runtime_ms + ran,
      active_ms: session.active_ms + ran,
    }),
  );
}

/** One cover per sample game for ?mock=covers and ?mock=fictional, served from dist-mock/covers. */
function coverAssets() {
  return allGames.flatMap((game) => {
    const file = coverFiles_.get(game.id);
    if (!file) return [];
    return {
      id: `asset-${game.id}`,
      game_id: game.id,
      asset_type: "cover",
      source: "scanned_local",
      file_path: `covers/${file}`,
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(`${ASSETS}covers/${file}`),
      tint: null,
      is_preferred: true,
    };
  });
}

/** A result of the discovery scan, for the discover dialog. */
function discovered(title: string, path: string, source: string, alreadyAdded = false, sameGame: SameGame | null = null) {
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

/** Games the look at start found, offered once with ?autodiscover=1 or ?autodiscover=first. */
const autoDiscover = params.get("autodiscover");
const foundAtStart = [
  discovered("Alan Wake 2", "C:/Epic Games/AlanWake2/AlanWake2.exe", "epic"),
  discovered("Diablo IV", "D:/BlizzardLibrary/Diablo IV/Diablo IV.exe", "battlenet"),
  discovered("Slay the Spire 2", "C:/Steam/steamapps/common/Slay the Spire 2/SlayTheSpire2.exe", "steam"),
];
let foundOffered = false;

/** Programs ignored in the preview, ?ignored=1 starts with one. */
let ignoredPrograms: IgnoredProgram[] =
  params.get("ignored") === "1"
    ? [{ path_key: "c:\\tools\\benchmark.exe", path: "C:\\Tools\\Benchmark.exe", title: "Benchmark", ignored_at: iso(now) }]
    : [];

const MOCK_CLOUD_PASSWORD = "correct horse battery";
const MOCK_SIGNUP_CODE = "river-lantern-42";
/** Whether the mock server asks for a sign-up code. */
const mockCodeRequired = ["code", "wrongcode"].includes(params.get("signup") ?? "");
/** The server of the mock account. */
const MOCK_CLOUD_SERVER = "https://vaultime.example.com";

function cloudSession(): CloudAuthSession {
  return {
    access_token: "preview",
    refresh_token: "preview",
    expires_at: iso(now + 15 * MINUTE_MS),
    refresh_expires_at: iso(now + 30 * DAY_MS),
    user: { id: "account-1", email: "player@example.com" },
    server: MOCK_CLOUD_SERVER,
  };
}

function cloudBackup(id: string, label: string, daysAgo: number, games: number, sessionCount: number): CloudBackupRecord {
  const uploaded = iso(now - daysAgo * DAY_MS);
  return {
    id,
    label,
    storage_key: id,
    checksum: "preview",
    size_bytes: 180_000 + games * 9_000,
    backup_created_at: uploaded,
    uploaded_at: uploaded,
    status: "complete",
    client_device_id: "preview",
    metadata_json: {
      local_backup_id: id,
      backup_version: 1,
      created_at: uploaded,
      app_version: "0.1.0",
      source_device_id: takeoverPreview ? "laptop" : "preview",
      overall_checksum: "preview",
      games_count: games,
      sessions_count: sessionCount,
      assets_count: games,
      asset_file_count: games,
      archive_format: "tar",
      encryption: "chacha20poly1305",
      archive_checksum: "preview",
      archive_size_bytes: 180_000,
      artwork_bytes: games * 1_200_000,
    },
  };
}

/** How the preview seals a PC name, which only its own mock opens. */
const MOCK_SEALED = "sealed:";

const cloudDevice: CloudDevice = {
  id: "device-1",
  client_device_id: "preview",
  device_name: "Vaultime Windows Desktop",
  platform: "windows",
  app_version: "0.1.0",
  sealed_name: `${MOCK_SEALED}Desktop`,
  registered_at: iso(now - 40 * DAY_MS),
  last_seen_at: iso(now),
};

function cloudReply(status: number, body: unknown) {
  return { status, body };
}

/** The PCs of the mock account: this one, the laptop, and two from earlier tests whose app sealed no name. */
let mockDevices: CloudDevice[] = [
  cloudDevice,
  { ...cloudDevice, id: "device-laptop", client_device_id: "laptop", sealed_name: `${MOCK_SEALED}Laptop`, last_seen_at: iso(now - 9 * HOUR_MS) },
  { ...cloudDevice, id: "device-test-1", client_device_id: "test-1", sealed_name: null, app_version: "0.5.0", last_seen_at: iso(now - 30 * HOUR_MS) },
  { ...cloudDevice, id: "device-test-2", client_device_id: "test-2", sealed_name: null, app_version: "0.5.0", last_seen_at: iso(now - 29 * HOUR_MS) },
];

/** Answers the cloud API as a server would, so the preview never reaches one. */
function mockCloud(method: string, path: string, body: Record<string, string>): { status: number; body: unknown } {
  switch (path) {
    case "/v1/auth/refresh":
      return cloudReply(200, cloudSession());
    case "/v1/auth/login":
      if (body.password !== MOCK_CLOUD_PASSWORD) {
        return cloudReply(401, { error: { code: "unauthorized", message: "invalid email or password" } });
      }
      return cloudReply(200, cloudSession());
    case "/v1/auth/signup":
      if (params.get("signup") === "closed") {
        return cloudReply(403, { error: { code: "forbidden", message: "this server takes no new accounts" } });
      }
      if (mockCodeRequired && body.signup_code !== MOCK_SIGNUP_CODE) {
        return cloudReply(403, { error: { code: "forbidden", message: "the sign-up code is not right" } });
      }
      return cloudReply(201, cloudSession());
    case "/v1/auth/password":
      if (body.current_password !== MOCK_CLOUD_PASSWORD) {
        return cloudReply(403, { error: { code: "forbidden", message: "the current password is wrong" } });
      }
      if ((body.new_password ?? "").length < 10) {
        return cloudReply(400, { error: { code: "bad_request", message: "password must be at least 10 characters long" } });
      }
      return cloudReply(200, cloudSession());
    case "/v1/devices/register":
      return cloudReply(200, cloudDevice);
    case "/v1/devices":
      return cloudReply(200, mockDevices);
    case "/v1/backups":
      return cloudReply(200, [cloudBackup("backup-2", "Before the reinstall", 2, 7, 38), cloudBackup("backup-1", "Backup", 16, 6, 24)]);
    case "/v1/storage":
      return cloudReply(200, { backup_bytes: 480_000, artwork_bytes: 8_700_000, limit_bytes: 2048 * 1024 * 1024 });
    default:
      if (path.startsWith("/v1/devices/") && method === "DELETE") {
        mockDevices = mockDevices.filter((each) => each.id !== path.slice("/v1/devices/".length));
        return cloudReply(204, "");
      }
      return cloudReply(404, { error: { code: "not_found", message: "not found" } });
  }
}

/** Types into a React controlled input. */
function typeInto(id: string, value: string) {
  const input = document.getElementById(id);
  if (!(input instanceof HTMLInputElement)) return;
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function clickButton(text: string) {
  [...document.querySelectorAll("button")].find((button) => button.textContent?.trim() === text)?.click();
}

const passwordStep = params.get("password");
if (passwordStep) {
  setTimeout(() => clickButton("Change password"), 800);
  if (passwordStep !== "open") {
    const next = passwordStep === "short" ? "short" : "a brand new passphrase";
    setTimeout(() => {
      typeInto("cloud-current-password", passwordStep === "wrong" ? "not my password" : MOCK_CLOUD_PASSWORD);
      typeInto("cloud-new-password", next);
      typeInto("cloud-new-password-confirm", passwordStep === "mismatch" ? `${next}!` : next);
    }, 1200);
    setTimeout(() => {
      const dialog = document.querySelector("[role=dialog]");
      [...(dialog?.querySelectorAll("button") ?? [])].find((button) => button.textContent?.trim() === "Change password")?.click();
    }, 1600);
  }
}

const signInStep = params.get("signin");
if (signInStep) {
  setTimeout(() => {
    if (signInStep !== "empty") {
      typeInto("cloud-login-email", "player@example.com");
      typeInto("cloud-login-password", signInStep === "wrong" ? "not my password" : MOCK_CLOUD_PASSWORD);
    }
  }, 800);
  setTimeout(() => clickButton("Sign in"), 1200);
}

const signUpStep = params.get("signup");
if (signUpStep) {
  setTimeout(() => {
    document.getElementById("cloud-signup-email")?.scrollIntoView();
    if (signUpStep !== "empty") {
      if (mockCodeRequired) {
        typeInto("cloud-signup-code", signUpStep === "code" ? MOCK_SIGNUP_CODE : "guess-1234");
      }
      typeInto("cloud-signup-email", "player@example.com");
      typeInto("cloud-signup-password", signUpStep === "short" ? "short" : MOCK_CLOUD_PASSWORD);
      typeInto("cloud-signup-backup-passphrase", "a long backup passphrase");
      typeInto("cloud-signup-backup-passphrase-confirm", signUpStep === "short" ? "a long backup" : "a long backup passphrase");
    }
  }, 800);
  setTimeout(() => clickButton("Create account"), 1200);
}

// ?scan=1 presses "Start the scan" in the discover dialog, open it with ?discover=1.
if (params.get("scan") === "1") {
  setTimeout(() => {
    const start = [...document.querySelectorAll("button")].find((button) => button.textContent?.includes("Start the scan"));
    start?.click();
  }, 800);
  // ?same=1 then scrolls to the game marked as another install of a library game.
  if (params.get("same") === "1") {
    setTimeout(() => {
      const marked = [...document.querySelectorAll("label")].find((label) => label.textContent?.startsWith("Same game as"));
      marked?.scrollIntoView({ block: "center" });
    }, 1400);
  }
}

// ?palette=1 opens the command palette once the app has rendered.
if (params.get("palette") === "1") {
  setTimeout(() => window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true })), 500);
}

// Picks a format and switches of the year card once it is open.
const shareFormat = params.get("shareformat");
if (params.get("share") === "1" && (shareFormat || params.get("sharegames") === "0")) {
  setTimeout(() => {
    const dialog = document.querySelector("[role=dialog]");
    const radio = [...(dialog?.querySelectorAll<HTMLElement>("[role=radio]") ?? [])].find(
      (candidate) => candidate.textContent?.toLowerCase().startsWith(shareFormat ?? ""),
    );
    if (shareFormat) radio?.click();
    if (params.get("sharegames") === "0") dialog?.querySelector<HTMLElement>("#share-games")?.click();
  }, 900);
}

// Appearance: ?theme=dark|light|system, ?ground=vault|graphite|midnight|moss|umber|garnet,
// ?accent= a swatch name or a hex color without the #, ?bg=1 for a sample
// background picture or ?bg=cover for dist-mock/covers/1.jpg, and ?dim= and
// ?blur= for its sliders. Changes on the settings page last until a reload.
const appearanceValues = new Map<string, string>();
for (const [param, key] of [
  ["theme", "appearance_mode"],
  ["ground", "appearance_ground"],
  ["dim", "background_dim"],
  ["blur", "background_blur"],
]) {
  const value = params.get(param);
  if (value) appearanceValues.set(key, value);
}
const accentParam = params.get("accent");
if (accentParam) appearanceValues.set("appearance_accent", /^[0-9a-f]{6}$/i.test(accentParam) ? `#${accentParam}` : accentParam);

/** A dusk landscape, standing in for a picture of the player's. */
function samplePicture(): string {
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1600 1000' preserveAspectRatio='xMidYMid slice'>
    <defs><linearGradient id='sky' x1='0' y1='0' x2='0' y2='1'>
      <stop offset='0' stop-color='#1d2b64'/><stop offset='0.55' stop-color='#c2557a'/><stop offset='0.8' stop-color='#f8b26a'/>
    </linearGradient></defs>
    <rect width='1600' height='1000' fill='url(#sky)'/>
    <circle cx='1150' cy='560' r='120' fill='#ffd89b'/>
    <path d='M0 700 L260 480 L480 640 L760 380 L1040 620 L1300 460 L1600 640 L1600 1000 L0 1000Z' fill='#3b2a4f'/>
    <path d='M0 820 L340 640 L620 780 L900 600 L1220 800 L1600 700 L1600 1000 L0 1000Z' fill='#1b1430'/>
  </svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

let backgroundPicture: string | null =
  params.get("bg") === "1" ? samplePicture() : params.get("bg") === "cover" ? `${ASSETS}covers/1.jpg` : null;

const frameRadius = DEMO ? DEMO_FRAME_RADIUS_PX : params.has("frame") ? Number(params.get("frame")) : null;
let windowBorder: HTMLDivElement | null = null;

/** A line around the page in the color Windows 11 gives the window's border. */
function drawWindowBorder(color: unknown) {
  if (frameRadius === null || typeof color !== "string") return;
  if (!windowBorder) {
    windowBorder = document.createElement("div");
    windowBorder.setAttribute("aria-hidden", "true");
    Object.assign(windowBorder.style, {
      position: "fixed",
      inset: "0",
      zIndex: "2147483647",
      pointerEvents: "none",
      border: "1px solid transparent",
      borderRadius: `${frameRadius}px`,
    });
    document.body.append(windowBorder);
  }
  windowBorder.style.borderColor = color;
}

/** Answers the appearance commands, undefined for every other command. */
function appearanceIpc(cmd: string, args: Record<string, unknown>): unknown {
  switch (cmd) {
    case "set_setting":
      if (String(args.key).startsWith("appearance_") || String(args.key).startsWith("background_")) {
        appearanceValues.set(String(args.key), String(args.value));
      }
      if (args.key === "cloud_backup") cloudBackupSetting = String(args.value);
      if (args.key === "cloud_server") cloudServerSetting = String(args.value);
      return true;
    case "get_background_image":
      return backgroundPicture;
    case "set_background_image":
      backgroundPicture = samplePicture();
      return backgroundPicture;
    case "set_background_from_game": {
      const cover = coverFiles ? coverAssets().find((asset) => asset.game_id === args.gameId) : undefined;
      backgroundPicture = cover?.image_url ?? samplePicture();
      return backgroundPicture;
    }
    case "clear_background_image":
      backgroundPicture = null;
      return true;
    case "set_window_look":
      drawWindowBorder((args.look as { border?: unknown } | undefined)?.border);
      return true;
    default:
      return undefined;
  }
}

// Window size on a 1920 by 1080 screen with a taskbar. ?window=<choice> starts
// with another choice, like extra_large, and ?screen=1536x816 sets the room
// for the window.
const MOCK_TITLE_BAR_PX = 32;
const mockPresets = [
  { name: "compact", width: 1024, height: 640 },
  { name: "standard", width: 1280, height: 800 },
  { name: "large", width: 1536, height: 960 },
  { name: "extra_large", width: 1920, height: 1200 },
] as const;
const [mockScreenWidth, mockScreenHeight] = (params.get("screen") ?? "1920x1032").split("x").map(Number);
let mockWindowChoice = (params.get("window") ?? "standard") as WindowSizeChoice;
function mockWindowSize(): WindowSizeState {
  const presets = mockPresets.map((preset) => ({
    ...preset,
    fits: preset.width <= mockScreenWidth && preset.height + MOCK_TITLE_BAR_PX <= mockScreenHeight,
  }));
  const chosen = presets.findIndex((preset) => preset.name === mockWindowChoice);
  const applied = presets.slice(0, chosen + 1).filter((preset) => preset.fits).at(-1)?.name ?? "free";
  return { choice: mockWindowChoice, applied: chosen < 0 ? "free" : applied, presets };
}

// Cover crop on a game page. ?cover=add picks a wide sample logo, see-through
// unless ?art=photo picks an opaque landscape, and ?cover=adjust frames the
// cover in use (with ?mock=covers). ?save=1 then presses "Use as cover".
// Saving draws the crop the way the core cuts it.
interface MockArt {
  image: CanvasImageSource;
  width: number;
  height: number;
  source: ArtworkSource;
}
const pickedCovers = new Map<string, { asset: GameAssetView; art: MockArt; crop: CropRect }>();
let pickedArt: MockArt | null = null;

function canvas(width: number, height: number) {
  const element = document.createElement("canvas");
  element.width = width;
  element.height = height;
  return { element, context: element.getContext("2d")! };
}

function sampleArt(photo: boolean): MockArt {
  const { element, context } = canvas(1600, photo ? 900 : 520);
  if (photo) {
    const sky = context.createLinearGradient(0, 0, 0, 900);
    sky.addColorStop(0, "#2b3f6b");
    sky.addColorStop(0.6, "#d9825b");
    context.fillStyle = sky;
    context.fillRect(0, 0, 1600, 900);
    context.fillStyle = "#f4d58d";
    context.beginPath();
    context.arc(1050, 520, 90, 0, Math.PI * 2);
    context.fill();
    context.fillStyle = "#1d2236";
    context.beginPath();
    context.moveTo(0, 900);
    context.lineTo(0, 600);
    context.lineTo(380, 380);
    context.lineTo(720, 640);
    context.lineTo(1100, 420);
    context.lineTo(1600, 700);
    context.lineTo(1600, 900);
    context.fill();
  } else {
    context.fillStyle = "#e8d6a6";
    context.font = "600 210px Georgia, serif";
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText("ELDEN RING", 800, 270);
    context.fillRect(260, 420, 1080, 6);
  }
  return mockArt(element, element.width, element.height, photo);
}

function mockArt(image: CanvasImageSource, width: number, height: number, opaque: boolean, crop: CropRect | null = null): MockArt {
  const preview = canvas(width, height);
  preview.context.drawImage(image, 0, 0, width, height);
  const backdrop = canvas(90, 120);
  if (opaque) {
    const scale = Math.max(90 / width, 120 / height);
    backdrop.context.filter = "blur(3px) brightness(0.45)";
    backdrop.context.drawImage(image, (90 - width * scale) / 2, (120 - height * scale) / 2, width * scale, height * scale);
  } else {
    backdrop.context.fillStyle = "#26200f";
    backdrop.context.fillRect(0, 0, 90, 120);
  }
  return {
    image,
    width,
    height,
    source: {
      preview_data_url: preview.element.toDataURL(opaque ? "image/jpeg" : "image/png"),
      backdrop_data_url: backdrop.element.toDataURL("image/jpeg"),
      width,
      height,
      from_original: true,
      crop,
    },
  };
}

function drawCover(art: MockArt, crop: CropRect): string {
  const { element, context } = canvas(360, 480);
  const backdrop = new Image();
  backdrop.src = art.source.backdrop_data_url;
  context.imageSmoothingQuality = "high";
  context.drawImage(backdrop, 0, 0, 360, 480);
  const scale = 360 / (crop.width * art.width);
  context.drawImage(art.image, -crop.x * art.width * scale, -crop.y * art.height * scale, art.width * scale, art.height * scale);
  return element.toDataURL("image/jpeg");
}

function saveCover(gameId: string, art: MockArt, crop: CropRect) {
  preferredCovers.delete(gameId);
  pickedCovers.set(gameId, {
    art,
    crop,
    asset: {
      id: `picked-${gameId}`,
      game_id: gameId,
      asset_type: "cover",
      source: "user_picked",
      file_path: "C:/Users/you/Pictures/cover art.png",
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(drawCover(art, crop)),
      tint: null,
      is_preferred: true,
    },
  });
  return gameAssets(gameId);
}

// Cover groups on a game page. ?covers=both gives each game images the player
// added and images Vaultime found, ?covers=added and ?covers=found only one
// kind. ?delete=<n> presses the delete button of the n-th image, ?confirm=1
// then confirms, and ?focus=delete puts the keyboard focus on the first one.
const coverMix = params.get("covers");
const deletedAssets = new Set<string>();
const mixedCovers = new Map<string, GameAssetView[]>();

/** A plain poster with a word on it, for sample covers. */
function posterArt(ground: string, ink: string, word: string): MockArt {
  const { element, context } = canvas(600, 900);
  context.fillStyle = ground;
  context.fillRect(0, 0, 600, 900);
  context.fillStyle = ink;
  context.font = "700 96px system-ui, sans-serif";
  context.textAlign = "center";
  context.fillText(word, 300, 760);
  return mockArt(element, 600, 900, true);
}

// ?posters=1 gives every game a drawn poster as its cover, so screenshots
// show artwork without third-party covers.
const showPosters = params.get("posters") === "1";

interface PosterRidge {
  color: string;
  base: number;
  height: number;
  steps: number;
  smooth?: boolean;
}

interface PosterStyle {
  sky: string[];
  glow: [x: number, y: number, radius: number, color: string];
  disc?: [x: number, y: number, radius: number, color: string];
  ring?: [x: number, y: number, radius: number, color: string];
  peak?: [x: number, y: number, color: string];
  stars: number;
  ridges: PosterRidge[];
  lines: string[];
  font: string;
  ink: string;
  cards?: boolean;
  planets?: boolean;
}

const POSTER_STYLES: Record<string, PosterStyle> = {
  "Elden Ring": {
    sky: ["#07060a", "#231b0c", "#4d3a12"],
    glow: [300, 330, 360, "rgba(255, 190, 80, 0.5)"],
    ring: [300, 330, 160, "#f3d27a"],
    stars: 30,
    ridges: [
      { color: "#2a2010", base: 620, height: 120, steps: 9 },
      { color: "#120e07", base: 720, height: 90, steps: 12 },
    ],
    lines: ["ELDEN RING"],
    font: "600 70px Georgia, serif",
    ink: "#f4e2ad",
  },
  "Hades II": {
    sky: ["#0d0518", "#33104a", "#6b1a4d"],
    glow: [400, 250, 300, "rgba(120, 255, 190, 0.32)"],
    disc: [400, 250, 74, "#dcffe9"],
    stars: 60,
    ridges: [
      { color: "#2a0d36", base: 600, height: 160, steps: 7 },
      { color: "#13061c", base: 700, height: 120, steps: 10 },
    ],
    lines: ["HADES II"],
    font: "700 92px 'Trebuchet MS', sans-serif",
    ink: "#e6ffd8",
  },
  Balatro: {
    sky: ["#2a0910", "#6f1222", "#1d4f58"],
    glow: [300, 420, 320, "rgba(255, 90, 90, 0.35)"],
    stars: 0,
    ridges: [{ color: "#0f2a30", base: 780, height: 40, steps: 6, smooth: true }],
    lines: ["BALATRO"],
    font: "400 104px Impact, sans-serif",
    ink: "#ffe9d2",
    cards: true,
  },
  "Hollow Knight": {
    sky: ["#050a14", "#16304c", "#3a5f86"],
    glow: [300, 320, 340, "rgba(190, 225, 255, 0.42)"],
    stars: 90,
    ridges: [
      { color: "#16263a", base: 560, height: 200, steps: 6 },
      { color: "#070d16", base: 690, height: 140, steps: 8 },
    ],
    lines: ["HOLLOW", "KNIGHT"],
    font: "600 72px Georgia, serif",
    ink: "#e9f0f8",
  },
  Celeste: {
    sky: ["#170e33", "#5c2a6e", "#ee8aa0"],
    glow: [300, 520, 320, "rgba(255, 170, 200, 0.4)"],
    stars: 120,
    peak: [330, 250, "#4a2670"],
    ridges: [{ color: "#1d1035", base: 720, height: 140, steps: 9 }],
    lines: ["CELESTE"],
    font: "300 86px 'Segoe UI', sans-serif",
    ink: "#ffffff",
  },
  "Stardew Valley": {
    sky: ["#2f7fd0", "#7cc3f0", "#d8f1ff"],
    glow: [450, 190, 220, "rgba(255, 236, 150, 0.55)"],
    disc: [450, 190, 58, "#fff0a0"],
    stars: 0,
    ridges: [
      { color: "#4f9d45", base: 560, height: 90, steps: 4, smooth: true },
      { color: "#2f6f34", base: 660, height: 70, steps: 5, smooth: true },
    ],
    lines: ["STARDEW", "VALLEY"],
    font: "700 76px 'Trebuchet MS', sans-serif",
    ink: "#fff6d4",
  },
  "Outer Wilds": {
    sky: ["#03020a", "#0b1230", "#24143f"],
    glow: [300, 430, 330, "rgba(255, 140, 60, 0.45)"],
    disc: [300, 430, 130, "#ff9440"],
    stars: 160,
    ridges: [],
    lines: ["OUTER", "WILDS"],
    font: "600 76px 'Segoe UI', sans-serif",
    ink: "#ffe2c6",
    planets: true,
  },
};

/** A poster in the spirit of the game, drawn for ?posters=1. */
function drawPoster(title: string, index: number): string {
  const style = POSTER_STYLES[title] ?? POSTER_STYLES["Elden Ring"];
  const { element, context } = canvas(600, 900);
  let state = 97 + index * 131;
  const next = () => {
    state = (state * 16807) % 2147483647;
    return state / 2147483647;
  };
  const sky = context.createLinearGradient(0, 0, 0, 900);
  style.sky.forEach((color, stop) => sky.addColorStop(stop / (style.sky.length - 1), color));
  context.fillStyle = sky;
  context.fillRect(0, 0, 600, 900);
  for (let star = 0; star < style.stars; star += 1) {
    context.fillStyle = `rgba(255, 255, 255, ${0.25 + next() * 0.6})`;
    context.beginPath();
    context.arc(next() * 600, next() * 620, 0.6 + next() * 1.6, 0, Math.PI * 2);
    context.fill();
  }
  const [glowX, glowY, glowRadius, glowColor] = style.glow;
  const glow = context.createRadialGradient(glowX, glowY, 0, glowX, glowY, glowRadius);
  glow.addColorStop(0, glowColor);
  glow.addColorStop(1, "rgba(0, 0, 0, 0)");
  context.fillStyle = glow;
  context.fillRect(0, 0, 600, 900);
  if (style.disc) {
    const [x, y, radius, color] = style.disc;
    context.fillStyle = color;
    context.beginPath();
    context.arc(x, y, radius, 0, Math.PI * 2);
    context.fill();
  }
  if (style.ring) {
    const [x, y, radius, color] = style.ring;
    context.strokeStyle = color;
    context.lineWidth = 7;
    context.beginPath();
    context.arc(x, y, radius, 0, Math.PI * 2);
    context.stroke();
    context.lineWidth = 3;
    context.beginPath();
    context.moveTo(x, y + radius);
    context.lineTo(x, 640);
    context.stroke();
  }
  if (style.planets) {
    for (const [x, y, radius, color] of [
      [470, 170, 34, "#5fb3a8"],
      [130, 300, 18, "#c9a46b"],
      [520, 420, 12, "#8d7cd6"],
    ] as const) {
      context.fillStyle = color;
      context.beginPath();
      context.arc(x, y, radius, 0, Math.PI * 2);
      context.fill();
    }
  }
  if (style.cards) {
    for (const [x, y, angle, color] of [
      [190, 360, -0.32, "#f3e6d0"],
      [300, 330, 0, "#ffffff"],
      [410, 360, 0.32, "#f3e6d0"],
    ] as const) {
      context.save();
      context.translate(x, y);
      context.rotate(angle);
      context.fillStyle = color;
      context.beginPath();
      context.roundRect(-70, -100, 140, 200, 14);
      context.fill();
      context.fillStyle = "#c8243a";
      context.font = "400 64px Impact, sans-serif";
      context.textAlign = "center";
      context.fillText(x === 300 ? "A" : "7", 0, 22);
      context.restore();
    }
  }
  if (style.peak) {
    const [x, y, color] = style.peak;
    context.fillStyle = color;
    context.beginPath();
    context.moveTo(-40, 800);
    context.lineTo(x - 60, y + 140);
    context.lineTo(x, y);
    context.lineTo(x + 50, y + 90);
    context.lineTo(x + 90, y + 70);
    context.lineTo(660, 760);
    context.fill();
    context.fillStyle = "rgba(255, 236, 245, 0.85)";
    context.beginPath();
    context.moveTo(x - 30, y + 70);
    context.lineTo(x, y);
    context.lineTo(x + 50, y + 90);
    context.lineTo(x + 20, y + 75);
    context.lineTo(x - 5, y + 95);
    context.fill();
  }
  for (const ridge of style.ridges) {
    context.fillStyle = ridge.color;
    context.beginPath();
    context.moveTo(0, 900);
    const points = Array.from({ length: ridge.steps + 1 }, (_, step) => [
      (step / ridge.steps) * 600,
      ridge.base - next() * ridge.height,
    ]);
    context.lineTo(points[0][0], points[0][1]);
    points.slice(1).forEach(([x, y], step) => {
      const [previousX, previousY] = points[step];
      if (ridge.smooth) context.quadraticCurveTo(previousX + (x - previousX) / 2, previousY, x, y);
      else context.lineTo(x, y);
    });
    context.lineTo(600, 900);
    context.fill();
  }
  const shade = context.createLinearGradient(0, 600, 0, 900);
  shade.addColorStop(0, "rgba(0, 0, 0, 0)");
  shade.addColorStop(1, "rgba(0, 0, 0, 0.55)");
  context.fillStyle = shade;
  context.fillRect(0, 600, 600, 300);
  context.fillStyle = style.ink;
  context.font = style.font;
  context.textAlign = "center";
  context.letterSpacing = "4px";
  context.shadowColor = "rgba(0, 0, 0, 0.45)";
  context.shadowBlur = 18;
  const lineHeight = parseInt(style.font.split(" ")[1], 10) * 1.05;
  style.lines.forEach((line, row) => {
    context.fillText(line, 300, 820 - (style.lines.length - 1 - row) * lineHeight);
  });
  return element.toDataURL("image/jpeg", 0.9);
}

const posterAssets = new Map<string, GameAssetView>();

function posterAsset(gameId: string): GameAssetView[] {
  const index = allGames.findIndex((game) => game.id === gameId);
  if (!showPosters || index < 0) return [];
  let asset = posterAssets.get(gameId);
  if (!asset) {
    asset = {
      id: `poster-${gameId}`,
      game_id: gameId,
      asset_type: "cover",
      source: "scanned_local",
      file_path: `C:/Games/${allGames[index].title}/poster.jpg`,
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(drawPoster(allGames[index].title, index)),
      tint: null,
      is_preferred: true,
    };
    posterAssets.set(gameId, asset);
  }
  return [asset];
}

function sampleCovers(gameId: string): GameAssetView[] {
  if (!coverMix) return [];
  let covers = mixedCovers.get(gameId);
  if (!covers) {
    const asset = (id: string, source: string, filePath: string, art: MockArt): GameAssetView => ({
      id: `${id}-${gameId}`,
      game_id: gameId,
      asset_type: "cover",
      source,
      file_path: filePath,
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(drawCover(art, toCrop(fillView(art), art))),
      tint: null,
      is_preferred: false,
    });
    const added = [
      asset("added-logo", "user_picked", "C:/Users/you/Pictures/logo.png", posterArt("#1d1530", "#e8d6a6", "LOGO")),
      asset("added-photo", "user_picked", "C:/Users/you/Pictures/key art.jpg", sampleArt(true)),
    ];
    const found = [
      asset("found-steam", "steam_cache", "C:/Steam/appcache/librarycache/library_600x900.jpg", posterArt("#0f3b4a", "#9fe3f0", "STEAM")),
      asset("found-folder", "scanned_local", "C:/Games/Game/art/background.jpg", posterArt("#3a1f12", "#f0b45a", "ART")),
    ];
    covers = coverMix === "added" ? added : coverMix === "found" ? found : [...added, ...found];
    mixedCovers.set(gameId, covers);
  }
  return covers;
}

/** The image each game uses as its cover, once Use as cover picked one. */
const preferredCovers = new Map<string, string>();

function gameAssets(gameId: string): GameAssetView[] {
  const picked = pickedCovers.get(gameId)?.asset;
  const covers = coverFiles ? coverAssets().filter((asset) => asset.game_id === gameId) : posterAsset(gameId);
  const listed = picked ? [picked, ...covers.map((asset) => ({ ...asset, is_preferred: false }))] : covers;
  const kept = [...listed, ...sampleCovers(gameId)].filter((asset) => !deletedAssets.has(asset.id));
  const preferred = preferredCovers.get(gameId);
  const all = kept.some((asset) => asset.id === preferred)
    ? kept.map((asset) => ({ ...asset, is_preferred: asset.id === preferred }))
    : kept;
  // As in the core, one image is always the cover.
  if (all.length > 0 && !all.some((asset) => asset.is_preferred)) all[0] = { ...all[0], is_preferred: true };
  return all;
}

const deleteStep = params.get("delete");
if (deleteStep || params.get("focus") === "delete") {
  setTimeout(() => {
    const section = [...document.querySelectorAll("section")].find((candidate) => candidate.querySelector("h2")?.textContent === "Cover");
    const buttons = [...(section?.querySelectorAll<HTMLButtonElement>('button[aria-label^="Delete "]') ?? [])];
    if (deleteStep) buttons[Number(deleteStep) - 1]?.click();
    else buttons[0]?.focus();
  }, 900);
  // ?confirm=1 then answers the question with Delete.
  if (params.has("confirm")) {
    setTimeout(() => {
      [...document.querySelectorAll("button")].find((button) => button.textContent?.trim() === "Delete")?.click();
    }, 1500);
  }
}

/**
 * The revision of the sample library, which moves when a session starts or
 * ends. Pages reload after their own changes.
 */
let revision = 0;
let runningKey = "";
function libraryRevision(): number {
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

/** A sample image as the core sends it, the thumbnail the image itself. */
function shownAt(src: string) {
  return { image_url: src, thumb_url: src };
}

function preferredAssets(): GameAssetView[] {
  return allGames.flatMap((game) => gameAssets(game.id).filter((asset) => asset.is_preferred));
}

async function openAsset(gameId: string, assetId: string): Promise<ArtworkSource> {
  const picked = pickedCovers.get(gameId);
  if (picked && picked.asset.id === assetId) return { ...picked.art.source, crop: picked.crop };
  const asset = gameAssets(gameId).find((candidate) => candidate.id === assetId);
  const image = new Image();
  image.src = asset?.image_url ?? "";
  await image.decode();
  pickedArt = mockArt(image, image.naturalWidth, image.naturalHeight, true);
  return { ...pickedArt.source, from_original: false };
}

const coverStep = params.get("cover");
if (coverStep) {
  const press = (label: string) =>
    [...document.querySelectorAll("button")].find((button) => button.textContent?.trim() === label)?.click();
  setTimeout(() => press(coverStep === "adjust" ? "Adjust" : "Add image"), 700);
  if (params.has("save")) setTimeout(() => press("Use as cover"), 1500);
}

// ?ledger=missing or ?ledger=broken shows the ledger with a problem.
const ledgerProblem = params.get("ledger");
let thisPc: ThisPc = {
  device_id: "preview",
  name: "Desktop",
  ledger: {
    key_id: "5f0c".padEnd(64, "0"),
    began_at: iso(now - 400 * DAY_MS),
    entries: 2417,
    covered_sessions: 1204,
    missing_sessions: ledgerProblem === "missing" ? 2 : 0,
    broken: ledgerProblem === "broken",
  },
  fresh: takeoverPreview,
};

/** The Laptop's backup, which a fresh install would take over unless asked not to. */
function laptopBackup(takeOver: boolean, restored: boolean): LocalBackupSummary {
  return {
    backup_id: "laptop-backup",
    backup_version: 1,
    created_at: iso(now - 3 * HOUR_MS),
    app_version: "0.4.0",
    source_device_id: "laptop",
    overall_checksum: "preview",
    games_count: 7,
    sessions_count: 52,
    assets_count: 7,
    asset_file_count: 7,
    backup_path: "D:\\Backups\\Laptop\\vaultime-backup-20261003T120000Z",
    restart_required: restored,
    continues_as: thisPc.fresh && takeOver ? { device_id: "laptop", name: "Laptop" } : null,
  };
}

mockIPC((cmd, payload) => {
  if (DEMO && (cmd.startsWith("plugin:") || LEFT_OUT_OF_DEMO.has(cmd))) return null;
  const args = (payload ?? {}) as Record<string, unknown>;
  const appearanceAnswer = appearanceIpc(cmd, args);
  if (appearanceAnswer !== undefined) return appearanceAnswer;
  switch (cmd) {
    case "get_app_version":
      return "0.7.1";
    case "get_platform":
      return "windows";
    case "is_development_build":
      return false;
    case "get_device_id":
    case "get_backup_device_id":
      return "preview";
    case "get_this_pc":
      return thisPc;
    case "list_devices":
      return devices;
    case "list_game_links":
      return gameLinks;
    case "link_game": {
      const gameId = String(args.gameId);
      gameLinks = gameLinks.filter((link) => link.game_id !== gameId);
      if (args.linkedGameId) {
        const target = String(args.linkedGameId);
        // Games that counted as it move along, so links never chain.
        gameLinks = gameLinks.map((link) => (link.linked_game_id === gameId ? { ...link, linked_game_id: target } : link));
        const linked = games.find((game) => game.id === gameId);
        gameLinks.push({
          game_id: gameId,
          title: linked?.title ?? "",
          origin_device_id: linked?.origin_device_id ?? null,
          linked_game_id: target,
          launcher_source: linked?.launcher_source ?? null,
          executable_path: linked?.executable_path ?? null,
          install_folder: linked?.install_folder ?? null,
        });
      }
      return null;
    }
    // ?sync=1: a sync folder with this PC, the laptop merged before and the Steam Deck not yet.
    case "get_sync_folder":
      return syncFolder;
    case "set_sync_folder":
      syncFolder = args.path ? `${String(args.path)}\\Vaultime` : null;
      return syncFolder;
    case "list_sync_folder_pcs":
      return syncFolder ? syncPcs : [];
    case "preview_sync_merge":
      return { ...mergePreview, device_id: String(args.deviceId), device_name: "Steam Deck", first_merge: true };
    case "merge_sync_backup":
      syncPcs = syncPcs.map((pc) => (pc.device_id === args.deviceId ? { ...pc, merged_before: true, newer: false } : pc));
      return {
        device_id: String(args.deviceId),
        device_name: "Steam Deck",
        sessions_added: 9,
        sessions_grown: 0,
        sessions_vouched: 0,
        failing: 0,
        games_added: 1,
        games_linked: 1,
        safety_backup_path: null,
      };
    case "discard_sync_merge":
      return null;
    // ?sync=1&waiting=1: the laptop's newer backup in the sync folder brings a new key.
    case "merge_due_sync_backups":
      return syncFolder && params.has("waiting")
        ? [{ device_id: "laptop", name: "Laptop", backup_id: syncPcs[1].backup_id, outcome: "new_key", sessions_added: 0, sessions_grown: 0 }]
        : [];
    case "inspect_sync_backup":
      return laptopBackup(true, false);
    case "restore_sync_backup":
      return laptopBackup(Boolean(args.takeOver), true);
    case "inspect_local_backup":
      return laptopBackup(true, false);
    case "import_local_backup":
      return laptopBackup(Boolean(args.takeOver), true);
    case "restore_remote_backup": {
      const summary = laptopBackup(Boolean(args.takeOver), true);
      return { backup: cloudBackup(String(args.backupId), "Backup", 2, 7, 52), restored_summary: summary };
    }
    case "preview_merge":
      return mergePreview;
    case "merge_backup":
      return {
        device_id: "laptop",
        device_name: "Laptop",
        sessions_added: 14,
        sessions_grown: 1,
        sessions_vouched: 0,
        failing: 1,
        games_added: 2,
        games_linked: 1,
        safety_backup_path: "C:\\Users\\you\\AppData\\Roaming\\com.vaultime.app\\backups\\vaultime-auto-20261003T150000Z",
      };
    case "list_cloud_pcs":
      return cloudPcs;
    case "preview_cloud_merge":
      return { ...mergePreview, device_id: "deck", device_name: "Steam Deck", first_merge: true };
    case "merge_cloud_backup":
      cloudPcs = cloudPcs.map((pc) => (pc.backup_id === args.backupId ? { ...pc, merged_before: true, newer: false } : pc));
      return {
        device_id: "deck",
        device_name: "Steam Deck",
        sessions_added: 9,
        sessions_grown: 0,
        sessions_vouched: 0,
        failing: 0,
        games_added: 1,
        games_linked: 1,
        safety_backup_path: null,
      };
    case "discard_cloud_merge":
      return null;
    // ?waiting=1: the laptop's newer backup brings a new key and waits.
    case "merge_due_cloud_backups":
      return params.has("waiting")
        ? [{ device_id: "laptop", name: "Laptop", backup_id: cloudPcs[0].backup_id, outcome: "new_key", sessions_added: 0, sessions_grown: 0 }]
        : [];
    case "rename_this_pc":
      thisPc = { ...thisPc, name: String(args.name).trim().slice(0, DEVICE_NAME_MAX_CHARS) || thisPc.name };
      return thisPc;
    case "list_games":
      if (params.has("loadfail")) throw { kind: "database", message: "Database is locked" };
      // A linked game counts as the game it is linked to.
      return allGames.filter((game) => !gameLinks.some((link) => link.game_id === game.id));
    case "list_earlier_playtime":
      return earlierPlaytime;
    case "list_status_changes":
      return statusChanges;
    case "set_game_status": {
      const change: GameStatusChange = {
        id: `status-${statusChanges.length + 1}`,
        game_id: String(args?.gameId),
        status: args?.status as GameStatusChange["status"],
        changed_at: new Date().toISOString(),
      };
      statusChanges = [...statusChanges, change];
      return change;
    }
    case "list_session_notes":
      return Object.entries(sessionNotes).map(([session_id, note]) => ({ session_id, note, updated_at: iso(now) }));
    case "set_session_note": {
      const id = String(args?.sessionId);
      const note = String(args?.note ?? "").trim();
      if (note) sessionNotes[id] = note;
      else delete sessionNotes[id];
      return note ? { session_id: id, note, updated_at: new Date().toISOString() } : null;
    }
    case "preview_steam_playtime":
      return steamPreview;
    case "import_steam_playtime":
      earlierPlaytime = steamPreview.games.map(toEarlier);
      return steamPreview;
    case "remove_steam_playtime": {
      const removed = earlierPlaytime.length;
      earlierPlaytime = [];
      return removed;
    }
    case "update_game": {
      const game = allGames.find((candidate) => candidate.id === args.id);
      const input = (args.input ?? {}) as UpdateGameInput;
      // As in the core, a field left out stays as it was.
      if (game) {
        if (typeof input.title === "string") game.title = input.title;
        if (typeof input.executable_path === "string") game.executable_path = input.executable_path;
        if (typeof input.install_folder === "string") game.install_folder = input.install_folder;
        if (typeof input.launcher_source === "string") game.launcher_source = input.launcher_source;
        if (typeof input.is_hidden === "boolean") game.is_hidden = input.is_hidden;
      }
      return game ?? null;
    }
    case "list_sessions": {
      // Copies, as the real IPC sends, so corrections show up as new data.
      const sessions = shownSessions();
      const list = {
        sessions,
        games: estimateGameTotals(sessions, Number(args.recentDays)),
        launchers: estimateLauncherTimes(sessions, allGames),
        unchecked: [] as string[],
      };
      // ?checking shows the first look after a start, with the chains checked seconds later.
      if (!params.has("checking")) return list;
      if (args.checked) return new Promise((resolve) => setTimeout(() => resolve(list), 6000));
      return { ...list, unchecked: sessions.filter((session) => session.ended_at_wall).map((session) => session.id) };
    }
    case "export_sessions":
      return allSessions.filter((session) => session.ended_at_wall).length;
    case "save_share_image":
      return null;
    case "plugin:dialog|save":
      return "C:/Users/you/Pictures/vaultime-2026.png";
    case "trim_session": {
      const session = allSessions.find((candidate) => candidate.id === args.sessionId);
      if (!session?.ended_at_wall) throw new Error("a running session cannot be corrected");
      const newEnd = new Date(String(args.endedAt)).getTime();
      const removed = Math.min(Math.max(0, new Date(session.ended_at_wall).getTime() - newEnd), session.runtime_ms);
      const idleCut = Math.min(removed, session.idle_ms);
      return correct(
        session,
        {
          ended_at_wall: iso(newEnd),
          runtime_ms: session.runtime_ms - removed,
          active_ms: session.active_ms - Math.min(removed - idleCut, session.active_ms),
          idle_ms: session.idle_ms - idleCut,
        },
        String(args.reason),
      );
    }
    case "discard_session": {
      const session = allSessions.find((candidate) => candidate.id === args.sessionId);
      if (!session?.ended_at_wall) throw new Error("a running session cannot be corrected");
      return correct(
        session,
        { ended_at_wall: session.ended_at_wall, runtime_ms: 0, active_ms: 0, idle_ms: 0 },
        String(args.reason),
      );
    }
    case "add_manual_session":
      return addManual(
        String(args.gameId),
        String(args.startedAt),
        Number(args.runtimeMs),
        String(args.reason ?? ""),
        typeof args.launcher === "string" ? args.launcher : null,
      );
    case "updates_managed_by":
      return null;
    case "session_screenshots":
      return mockScreenshots(Array.isArray(args.sessionIds) ? args.sessionIds.map(String) : []);
    case "steam_screenshot":
      return `${ASSETS}shots/${String(args.file)}`;
    case "get_notable_events_for_game": {
      const ids = new Set(shownSessions().filter((session) => session.game_id === args.gameId).map((session) => session.id));
      return events.filter((event) => ids.has(event.session_id) && event.event_type !== "heartbeat");
    }
    case "get_active_sessions": {
      const running = runningNow();
      const countedAt = Date.now();
      return {
        sessions: running,
        played_today_ms: estimatePlayedToday(sessionsNow()),
        counted_at_ms: Object.fromEntries(running.map((session) => [session.id, countedAt])),
        revision: libraryRevision(),
      };
    }
    case "get_library_revision":
      return libraryRevision();
    case "get_journal_week":
      return estimateJournalWeek(
        sessionsNow(),
        String(args.from),
        Date.now(),
        statusChanges,
        Object.fromEntries(earlierPlaytime.map((entry) => [entry.game_id, entry.earlier_ms])),
      );
    case "get_year_play":
      return estimateYearPlay(sessionsNow(), Number(args.year), Date.now(), allGames);
    case "get_all_time_play":
      return estimateAllTimePlay(sessionsNow(), Date.now(), allGames);
    case "get_recent_play":
      return estimateRecentPlay(sessionsNow(), Number(args.days));
    case "get_steps_aside_hint":
      return null;

    case "list_settings":
      return [
        { key: "idle_threshold_seconds", value: "300", updated_at: iso(now) },
        // ?whatsnew=1: just updated from an older version.
        { key: "whats_new_seen", value: params.has("whatsnew") ? "0.7.0" : "0.7.1", updated_at: iso(now) },
        ...(cloudBackupSetting === null ? [] : [{ key: "cloud_backup", value: cloudBackupSetting, updated_at: iso(now) }]),
        ...(cloudServerSetting === null ? [] : [{ key: "cloud_server", value: cloudServerSetting, updated_at: iso(now) }]),
        ...[...appearanceValues].map(([key, value]) => ({ key, value, updated_at: iso(now) })),
      ];
    case "get_tracking_diagnostics":
      return { platform: "windows", running: true, foreground_detection: "win32_api", idle_detection: "win32_api", controller_detection: "xinput_hid", controllers_connected: 1, poll_interval_seconds: 5 };
    case "load_cloud_session_secure":
      return signedIn ? JSON.stringify(cloudSession()) : null;
    case "seal_pc_name":
      return `${MOCK_SEALED}${thisPc.name}`;
    case "open_pc_names":
      return (args.sealed as (string | null)[]).map((sealed) =>
        sealed?.startsWith(MOCK_SEALED) ? sealed.slice(MOCK_SEALED.length) : null,
      );
    case "check_cloud_server": {
      if (params.get("server") === "missing") throw { kind: "cloud", message: "no Vaultime server answers at that address." };
      const typed = String(args.address).trim().replace(/\/+$/, "");
      return {
        address: typed.includes("://") ? typed : `https://${typed}`,
        signups_open: params.get("signup") !== "closed",
        signup_code_required: mockCodeRequired,
      };
    }
    case "cloud_request":
      return params.get("offline") === "1"
        ? { kind: "unreachable" }
        : { kind: "answer", ...mockCloud(String(args.method), String(args.path), (args.body ?? {}) as Record<string, string>) };
    case "has_cloud_backup_key_secure":
      return signedIn;
    case "tray_status":
      return "shown";
    case "get_window_size":
      return mockWindowSize();
    case "set_window_size":
      mockWindowChoice = args.choice as WindowSizeChoice;
      return mockWindowSize();
    case "get_auto_backup_folder":
      return "C:/Users/you/AppData/Roaming/com.vaultime.app/backups";
    // Made-up finds beside the made-up games, so the demo shows no real ones.
    case "discover_steam_games":
      if (scenario === "fictional") {
        return [
          discovered(games[0].title, "C:/Steam/steamapps/common/Velvet Static/VelvetStatic.exe", "steam", true),
          discovered("Tidecrown", "D:/SteamLibrary/steamapps/common/Tidecrown/Tidecrown.exe", "steam"),
          discovered("Quietward", "D:/SteamLibrary/steamapps/common/Quietward/bin/Quietward.exe", "steam"),
        ];
      }
      return [
        discovered("Balatro", "C:/Steam/steamapps/common/Balatro/Balatro.exe", "steam", true),
        discovered("Slay the Spire 2", "C:/Steam/steamapps/common/Slay the Spire 2/SlayTheSpire2.exe", "steam"),
        // Real Steam paths get long, the list has to cut them.
        discovered(
          "Warhammer 40,000: Space Marine 2",
          "D:/SteamLibrary/steamapps/common/Space Marine 2/client_pc/root/bin/pc/Warhammer 40000 Space Marine 2 - Retail.exe",
          "steam",
        ),
        discovered("Ghost of Tsushima DIRECTOR'S CUT", "D:/SteamLibrary/steamapps/common/Ghost of Tsushima DIRECTOR'S CUT/GhostOfTsushima.exe", "steam"),
        discovered("Hades II", "D:/SteamLibrary/steamapps/common/Hades II/Ship/Hades2.exe", "steam"),
        discovered("Crab Champions", "D:/SteamLibrary/steamapps/common/Crab Champions/CrabChampions/Binaries/Win64/CrabChampions-Win64-Shipping.exe", "steam"),
        discovered("Counter-Strike 2", "D:/SteamLibrary/steamapps/common/Counter-Strike Global Offensive/game/bin/win64/cs2.exe", "steam"),
        discovered("Sun Haven", "D:/SteamLibrary/steamapps/common/Sun Haven/Sun Haven.exe", "steam"),
        discovered("Baldur's Gate 3", "D:/SteamLibrary/steamapps/common/Baldurs Gate 3/bin/bg3.exe", "steam"),
        discovered("Cyberpunk 2077", "D:/SteamLibrary/steamapps/common/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe", "steam"),
      ];
    case "discover_launcher_games":
      if (scenario === "fictional") {
        return [
          discovered("Ember Atlas", "C:/GOG Games/Ember Atlas/EmberAtlas.exe", "gog"),
          discovered(games[3].title, "C:/XboxGames/Moss and Marrow/Content/MossAndMarrow.exe", "xbox", false, {
            game_id: games[3].id,
            title: games[3].title,
            launcher_source: games[3].launcher_source,
          }),
        ];
      }
      return [
        discovered("Alan Wake 2", "C:/Epic Games/AlanWake2/AlanWake2.exe", "epic"),
        discovered("Stardew Valley", "C:/GOG Games/Stardew Valley/Stardew Valley.exe", "gog"),
        discovered("Diablo IV", "D:/BlizzardLibrary/Diablo IV/Diablo IV.exe", "battlenet"),
        discovered("Genshin Impact", "C:/Program Files/HoYoPlay/games/Genshin Impact game/GenshinImpact.exe", "hoyoplay"),
        // The fourth game from the Xbox app too, which adding links to the Steam copy.
        discovered(games[3].title, `C:/XboxGames/${games[3].title}/Content/${games[3].title.replace(/\s/g, "")}.exe`, "xbox", false, {
          game_id: games[3].id,
          title: games[3].title,
          launcher_source: games[3].launcher_source,
        }),
      ];
    // ?away=1: the second game is timed on a handheld since 42 minutes.
    case "get_away_timer":
      return awayTimer;
    case "start_away_timer":
      awayTimer = { game_id: args.gameId as string, started_at: iso(Date.now()) };
      return awayTimer;
    case "clear_away_timer":
      awayTimer = null;
      return null;
    // ?seen=1: a game from the games folder ran for a while.
    case "list_seen_games":
      return params.has("seen")
        ? [{ ...discovered("Ember Atlas", "C:/Games/Ember Atlas/EmberAtlas.exe", "folder_scan"), front_seconds: 25 * 60 }]
        : [];
    case "get_default_scan_paths":
      return ["C:/Games"];
    case "discover_games":
      if (scenario === "fictional") {
        return [
          discovered("Paper Comet", "C:/Games/Paper Comet/PaperComet.exe", "folder_scan"),
          // Inside the GOG game's folder, so the dialog leaves it out.
          discovered("EmberAtlasSetup", "C:/GOG Games/Ember Atlas/EmberAtlasSetup.exe", "folder_scan"),
        ];
      }
      return [
        discovered("Some Indie Game", "C:/Games/Some Indie Game/Game.exe", "folder_scan"),
        // Inside the GOG game's folder, so the dialog leaves it out.
        discovered("StardewModdingAPI", "C:/GOG Games/Stardew Valley/StardewModdingAPI.exe", "folder_scan"),
      ];
    case "list_found_games":
      return autoDiscover && !foundOffered
        ? { games: foundAtStart, since_last: autoDiscover !== "first" }
        : { games: [], since_last: false };
    case "remember_offered_games":
      foundOffered = true;
      return (args.paths as string[]).length;
    case "list_game_assets":
      return gameAssets(String(args.gameId));
    case "get_cover_data_urls": {
      // Sample covers are files of the preview or data URLs, which a canvas can save.
      const wanted = new Set(args.gameIds as string[]);
      return Object.fromEntries(
        preferredAssets().flatMap((asset) => (wanted.has(asset.game_id) && asset.image_url ? [[asset.game_id, asset.image_url]] : [])),
      );
    }
    case "list_preferred_game_assets":
      // The core sends each cover with its colors.
      return Promise.all(
        preferredAssets().map(async (asset) => ({
          ...asset,
          tint: asset.image_url ? await artOfImage(asset.image_url) : null,
        })),
      );
    case "list_ignored_programs":
      return ignoredPrograms;
    case "ignore_program": {
      const path = String(args.path);
      if (!ignoredPrograms.some((program) => program.path === path)) {
        ignoredPrograms.unshift({ path_key: path.toLowerCase(), path, title: String(args.title), ignored_at: iso(Date.now()) });
      }
      return null;
    }
    case "allow_program":
      ignoredPrograms = ignoredPrograms.filter((program) => program.path_key !== args.pathKey);
      return true;
    case "set_game_steps_aside": {
      const game = games.find((entry) => entry.id === args.gameId);
      if (!game) return null;
      const metadata = JSON.parse(game.metadata_json || "{}");
      game.metadata_json = JSON.stringify({ ...metadata, steps_aside: Boolean(args.stepsAside) || undefined });
      return game;
    }
    case "get_folder_match": {
      const game = games.find((entry) => entry.id === args.gameId);
      if (!game?.executable_path || !game.install_folder || game.origin_device_id) return "unused";
      return FOLDER_MATCH_LAUNCHERS.includes(game.launcher_source ?? "") ? "counts" : "unused";
    }
    case "set_game_favorite": {
      const game = games.find((entry) => entry.id === args.gameId);
      if (!game) return null;
      const metadata = JSON.parse(game.metadata_json || "{}");
      game.metadata_json = JSON.stringify({ ...metadata, favorite: Boolean(args.favorite) || undefined });
      return { ...game };
    }
    case "get_play_totals":
      return estimatePlayTotals(
        shownSessions(),
        String(args.from),
        String(args.to),
        args.bucket as PlayBucket,
        (args.gameId as string | null) ?? null,
      );
    case "plugin:updater|check":
      return params.get("update") === "1"
        ? { rid: 1, currentVersion: "0.3.0", version: "0.3.1", date: iso(now), body: "", rawJson: {} }
        : null;
    case "plugin:dialog|open":
      return "C:/Users/you/Pictures/cover art.png";
    case "open_artwork_file":
      pickedArt = sampleArt(params.get("art") === "photo");
      return pickedArt.source;
    case "open_game_asset_source":
      return openAsset(String(args.gameId), String(args.assetId));
    case "import_game_asset":
      return pickedArt ? saveCover(String(args.gameId), pickedArt, args.crop as CropRect) : [];
    case "delete_game_asset": {
      const gameId = String(args.gameId);
      deletedAssets.add(String(args.assetId));
      if (pickedCovers.get(gameId)?.asset.id === args.assetId) pickedCovers.delete(gameId);
      return gameAssets(gameId);
    }
    case "crop_game_asset": {
      const gameId = String(args.gameId);
      const picked = pickedCovers.get(gameId);
      const art = picked && picked.asset.id === args.assetId ? picked.art : pickedArt;
      return art ? saveCover(gameId, art, args.crop as CropRect) : gameAssets(gameId);
    }
    case "create_game":
      return addGame(args.input as CreateGameInput);
    case "import_discovered_games":
      return (args.discoveries as DiscoveredGame[]).map((found) =>
        addGame({
          title: found.title,
          executable_path: found.executable_path,
          install_folder: found.install_folder,
          launcher_source: found.source,
        }),
      );
    case "delete_game": {
      const index = allGames.findIndex((game) => game.id === args.id);
      if (index < 0) return false;
      allGames.splice(index, 1);
      // Its sessions and links go with it, as in the core.
      for (const list of [allSessions, running]) {
        for (let at = list.length - 1; at >= 0; at -= 1) {
          if (list[at].game_id === args.id) list.splice(at, 1);
        }
      }
      gameLinks = gameLinks.filter((link) => link.game_id !== args.id && link.linked_game_id !== args.id);
      return true;
    }
    case "scan_game_assets":
      return gameAssets(String(args.gameId));
    case "set_preferred_game_asset":
      preferredCovers.set(String(args.gameId), String(args.assetId));
      return true;
    case "preview_trim":
      return trimmed(String(args.sessionId), String(args.endedAt));
    case "export_local_backup":
      return {
        ...laptopBackup(false, false),
        backup_id: "this-pc-backup",
        source_device_id: thisPc.device_id,
        backup_path: `${String(args.destinationDir)}\\vaultime-backup-20261117T180000Z`,
      };
    case "upload_remote_backup": {
      const backup = cloudBackup("backup-3", String(args.label ?? "Backup"), 0, allGames.length, allSessions.length);
      return { backup, payload_summary: backup.metadata_json, artwork_uploaded: 0 };
    }
    case "store_cloud_session_secure":
    case "clear_cloud_session_secure":
    case "store_cloud_backup_key_secure":
    case "clear_cloud_backup_key_secure":
      return true;
    default:
      // Everything else answers with an empty result.
      return cmd.startsWith("list_") || cmd.startsWith("get_") ? [] : null;
  }
});
