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
// password dialog on the cloud page. Signed out, ?signin=empty|wrong|ok,
// ?recover=open|wrong|ok and ?signup=empty|short|closed|code|wrongcode|ok
// fill and send the forms of the cloud page, code and wrongcode on a server
// that asks for a sign-up code. ?oldaccount=1 signs this PC in with 0.7,
// ?oldaccount=nokey without its backup key, so the account moves. ?moved=1
// lets another install back up as this PC. ?link=asking lets a phone ask to
// join once the code for it shows. ?pair=asking and ?pair=waiting drive
// pairing over the network at home, see mock/pairing.ts.
// ?server=1 remembers the mock server, so a signed out page connects to it,
// and ?server=missing makes every address fail its check.
// ?cover=add|adjust opens the cover crop dialog on a game page. ?sidebyside=1
// fills the three days before today with games that ran side by side.
// ?midnight=1 fills the week with sessions that run past midnight.
// ?live=<n> runs the n-th game, from 1, in place of the first, or on a phone
// holds back its play, so Home's header shows another game and its marks.
// ?update=1 offers a new version. ?ignored=1 lists an ignored program.
// ?posters=1 draws a poster for every game, for screenshots of the README.
// /stats?share=1 opens the year card, /stats?month=2026-11&share=month the
// card of that month, ?shareformat=square|story picks a format and
// ?sharegames=0 leaves titles and covers off. ?quiet=1 leaves a
// year with little play. /stats/year?chapter=<n> shows the n-th chapter of
// Year in games.
// ?autodiscover=1 offers games the first look found, and ?autodiscover=added
// asks about games a later look added. They come once, as in the app.
// The fourth game has a GOG install linked to it, and ?discover=1&scan=1&same=1
// shows a discovered Xbox copy of it marked as the same game.
// ?loadfail=1 fails to load the library, as the core reports it.
// ?nearby=1 has Android let a phone reach its computer at home, so
// Devices at home leaves out the line that asks for Nearby devices.
// ?pausing=0 has Android never pause Vaultime, so a phone's Home leaves out
// the line about it, as the store pictures show it. ?waiting=0 has a phone's
// read hold no play back, so Home leaves out the line about that too, and
// ?clockguess=0 leaves out the line about play that may show twice.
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
// ?clock=<local time> sets the preview's clock, see dev/mock/clock.ts.

import "@/dev/mock/clock";
import { mockIPC } from "@tauri-apps/api/mocks";
import {
  DAY_MS,
  DEVICE_NAME_MAX_CHARS,
  FOLDER_MATCH_LAUNCHERS,
  HOUR_MS,
  MINUTE_MS,
  STAND_IN_PLATFORM,
} from "@/lib/constants";
import { DEMO } from "@/lib/demo";
import { artOfImage } from "@/dev/mock-art";
import {
  ASSETS,
  iso,
  LEFT_OUT_OF_DEMO,
  mockStart,
  now,
  params,
  scenario,
  takeoverPreview,
} from "@/dev/mock/scenario";
import { mockPhone } from "@/dev/mock/phone";
import { MAC, PHONE } from "@/lib/platform";
import {
  addGame,
  allGames,
  allSessions,
  addedAtStart,
  autoDiscover,
  correctedCopies,
  devices,
  discovered,
  foldedCopies,
  foundAtStart,
  softwareAtStart,
  gameLinks,
  games,
  libraryRevision,
  mockScreenshots,
  running,
  runningNow,
  sessionsNow,
  setGameLinks,
  shownSessions,
  trimmed,
} from "@/dev/mock/library";
import { addManual, correct, events, mergePreview, sessionNotes, steamPreview, toEarlier } from "@/dev/mock/history";
import { cloudBackup, cloudIpc, mockCodeRequired } from "@/dev/mock/cloud";
import { pairingIpc } from "@/dev/mock/pairing";
import { type MockArt, mockArt, sampleArt } from "@/dev/mock/art";
import { deletedAssets, gameAssets, pickedCovers, preferredAssets, preferredCovers, saveCover } from "@/dev/mock/covers";
import {
  appearanceIpc,
  appearanceValues,
  cloudBackupSetting,
  cloudServerSetting,
  monthRecapPutAwaySetting,
} from "@/dev/mock/appearance";
import "@/dev/mock/drivers";
import {
  estimateGameTotals,
  estimateLauncherTimes,
  estimatePlayBefore,
  estimateMilestones,
  estimateJournalWeek,
  estimatePlayedToday,
  estimateRecentPlay,
  estimateAllTimePlay,
  estimateYearPlay,
  estimateMonthPlay,
} from "@/test/play-estimates";
import { estimatePlayTotals } from "@/test/play-totals";
import type {
  ArtworkSource,
  CloudPc,
  CreateGameInput,
  DiscoveredGame,
  FolderPc,
  AwayTimer,
  CropRect,
  EarlierPlaytime,
  GameStatusChange,
  IgnoredProgram,
  LedgerKeyState,
  LocalBackupSummary,
  PlayBucket,
  SessionList,
  ThisPc,
  UpdateGameInput,
  WindowSizeChoice,
  WindowSizeState,
} from "@/lib/types";

// The state only the commands change stays here, as a module cannot assign a
// binding it imports.
let syncFolder: string | null = params.has("sync") ? "D:\\Dropbox\\Vaultime" : null;
/** The recovery key a sync folder picked in the sample data shows. */
const MOCK_FOLDER_RECOVERY_KEY = "R4QZ-8JNM-2WXT-C6PD-H9KV-3FBG-M7AE";
const MOCK_NEW_RECOVERY_KEY = { key: MOCK_FOLDER_RECOVERY_KEY, check: "5e".repeat(16) };
let folderKey = params.get("folderkey") ?? "open";
// ?recoverykey=unconfirmed: the recovery key of ?sync=1 showed, but the player did not say they keep it.
let recoveryKept = params.get("recoverykey") !== "unconfirmed";
/** The code that lets a PC into the sync folder in the sample data. */
const MOCK_JOIN_CODE = "8FQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
let awayTimer: AwayTimer | null = params.has("away")
  ? { game_id: games[1].id, started_at: iso(Date.now() - 42 * MINUTE_MS), length_known: true }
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
    storage: "sealed",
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
    storage: "sealed",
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
    // ?plainpc=1 has it write plain backups still.
    storage: params.has("plainpc") ? "plain" : "sealed",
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

// Statuses, so the journal and the library show them.
let statusChanges: GameStatusChange[] =
  scenario === "empty"
    ? []
    : [
        { id: "status-0", game_id: "game-4", status: "playing", changed_at: iso(now - 200 * DAY_MS) },
        { id: "status-1", game_id: "game-5", status: "backlog", changed_at: iso(now - 30 * DAY_MS) },
        { id: "status-2", game_id: "game-6", status: "playing", changed_at: iso(now - 20 * DAY_MS) },
        { id: "status-3", game_id: "game-2", status: "finished", changed_at: iso(now - DAY_MS - 3 * HOUR_MS) },
        { id: "status-4", game_id: "game-7", status: "dropped", changed_at: iso(now - 9 * DAY_MS) },
        { id: "status-5", game_id: "game-3", status: "on_hold", changed_at: iso(now - 2 * DAY_MS - 5 * HOUR_MS) },
      ];

let earlierPlaytime: EarlierPlaytime[] = params.get("earlier") === "1" ? steamPreview.games.map(toEarlier) : [];

let foundOffered = false;
let addedKept = false;

/** Programs ignored in the preview, ?ignored=1 starts with one. */
let ignoredPrograms: IgnoredProgram[] =
  params.get("ignored") === "1"
    ? [{ path_key: "c:\\tools\\benchmark.exe", path: "C:\\Tools\\Benchmark.exe", title: "Benchmark", ignored_at: iso(now) }]
    : [];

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
/** How far the clock was set back in each session whose log notes it. */
function setBackMs(): Record<string, number> {
  const back: Record<string, number> = {};
  for (const event of events) {
    if (event.event_type !== "clock_step") continue;
    const offset = (JSON.parse(event.payload_json) as { offset_ms?: number }).offset_ms ?? 0;
    if (offset < 0) back[event.session_id] = -offset;
  }
  return back;
}

function mockWindowSize(): WindowSizeState {
  const presets = mockPresets.map((preset) => ({
    ...preset,
    fits: preset.width <= mockScreenWidth && preset.height + MOCK_TITLE_BAR_PX <= mockScreenHeight,
  }));
  const chosen = presets.findIndex((preset) => preset.name === mockWindowChoice);
  const applied = presets.slice(0, chosen + 1).filter((preset) => preset.fits).at(-1)?.name ?? "free";
  return { choice: mockWindowChoice, applied: chosen < 0 ? "free" : applied, presets };
}

let pickedArt: MockArt | null = null;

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

// ?ledger=missing or ?ledger=broken shows the ledger with a problem, and
// ?key=waiting, unkept or in_file where its key stands. ?copied shows a PC
// that started from a copy of the Laptop's data folder.
const ledgerProblem = params.get("ledger");
const keyStates: LedgerKeyState[] = ["ready", "waiting", "unkept", "in_file"];
const keyState = keyStates.find((state) => state === params.get("key")) ?? "ready";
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
    goes_on: true,
  },
  fresh: takeoverPreview,
  key: keyState,
  copied_from: params.has("copied") ? "Laptop" : null,
  copy_backup: params.has("copied") ? "C:\\Users\\Kim\\AppData\\Roaming\\com.vaultime.app\\backups\\vaultime-copied-20261208T120000Z" : null,
};

/** The Laptop's backup, which a fresh install would take over unless asked not to. */
function laptopBackup(takeOver: boolean): LocalBackupSummary {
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
    continues_as: (thisPc.fresh || thisPc.copy_backup) && takeOver ? { device_id: "laptop", name: "Laptop" } : null,
  };
}

mockIPC((cmd, payload) => {
  if (DEMO && (cmd.startsWith("plugin:") || LEFT_OUT_OF_DEMO.has(cmd))) return null;
  const args = (payload ?? {}) as Record<string, unknown>;
  const appearanceAnswer = appearanceIpc(cmd, args);
  if (appearanceAnswer !== undefined) return appearanceAnswer;
  const cloudAnswer = cloudIpc(cmd, args);
  if (cloudAnswer !== undefined) return cloudAnswer;
  const pairingAnswer = pairingIpc(cmd, args, mergePreview);
  if (pairingAnswer !== undefined) return pairingAnswer;
  switch (cmd) {
    case "get_app_version":
      return "0.8.0";
    case "is_development_build":
      return false;
    case "get_device_id":
      return "preview";
    case "get_this_pc":
      return thisPc;
    case "list_devices":
      return devices;
    case "list_shared_play":
      // A stand-in's backups never came in, as its sessions came in another's.
      return devices.flatMap((device) =>
        device.id !== "preview" && device.merged_at && device.platform !== STAND_IN_PLATFORM
          ? [{ device_id: device.id, made_at: device.merged_at }]
          : [],
      );
    case "list_game_links":
      return gameLinks;
    case "link_game": {
      const gameId = String(args.gameId);
      setGameLinks(gameLinks.filter((link) => link.game_id !== gameId));
      if (args.linkedGameId) {
        const target = String(args.linkedGameId);
        // Games that counted as it move along, so links never chain.
        setGameLinks(gameLinks.map((link) => (link.linked_game_id === gameId ? { ...link, linked_game_id: target } : link)));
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
    // A folder picked anew is encrypted. ?folderkey=plain|locked|keyring_locked|behind|newer gives the key of ?sync=1.
    case "set_sync_folder":
      syncFolder = args.path ? `${String(args.path)}\\Vaultime` : null;
      recoveryKept = !args.path;
      return { folder: syncFolder, recovery_key: args.path ? MOCK_NEW_RECOVERY_KEY : null, no_keyring: false };
    case "sync_folder_step_runs":
      return null;
    case "sync_folder_key_state":
      return syncFolder
        ? {
            encryption: folderKey,
            key_file_gone: false,
            key_damaged: false,
            kept_key: "never",
            changed_by: folderKey === "behind" ? "Laptop" : null,
            changed_here: false,
            unchecked: [],
            forged: [],
            key_file_missing: false,
            unread: 0,
            recovery_key: recoveryKept ? "kept" : "unconfirmed",
            account_refused: null,
          }
        : null;
    case "change_sync_folder_key":
      recoveryKept = false;
      return MOCK_NEW_RECOVERY_KEY;
    case "confirm_sync_folder_recovery_key":
      recoveryKept = true;
      return null;
    case "open_sync_folder_with_account":
      return false;
    case "encrypt_sync_folder":
      folderKey = "open";
      recoveryKept = false;
      return MOCK_NEW_RECOVERY_KEY;
    case "delete_sync_folder_plain_backups":
      syncPcs = syncPcs.filter((pc) => pc.device_id !== args.deviceId);
      return null;
    case "open_sync_folder_with_recovery_key":
      if (String(args.recoveryKey).trim().toUpperCase() !== MOCK_FOLDER_RECOVERY_KEY) {
        throw new Error("That recovery key does not open the sync folder. Each change of the key brings a new one.");
      }
      folderKey = "open";
      return null;
    case "save_sync_folder_recovery_key":
      return String(args.path);
    // ?joincode=asking has a PC type the code this PC shows.
    case "offer_sync_folder_code":
      return { code: MOCK_JOIN_CODE, step: { step: "waiting" } };
    case "look_at_sync_folder_code":
      return { code: MOCK_JOIN_CODE, step: { step: params.get("joincode") === "asking" ? "asking" : "waiting" } };
    case "let_in_sync_folder_pc":
      return { code: MOCK_JOIN_CODE, step: { step: "answered" } };
    case "take_sync_folder_code":
    case "wait_for_sync_folder_key":
      return { step: "waiting" };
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
      return laptopBackup(true);
    case "restore_sync_backup":
      return laptopBackup(Boolean(args.takeOver));
    case "inspect_local_backup":
      return laptopBackup(true);
    case "import_local_backup":
      return laptopBackup(Boolean(args.takeOver));
    case "cloud_restore": {
      const summary = laptopBackup(Boolean(args.takeOver));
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
    case "cloud_pcs":
      return cloudPcs;
    case "cloud_preview_merge":
      return { ...mergePreview, device_id: "deck", device_name: "Steam Deck", first_merge: true };
    case "cloud_merge":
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
    case "cloud_merge_due":
      return params.has("waiting")
        ? [{ device_id: "laptop", name: "Laptop", backup_id: cloudPcs[0].backup_id, outcome: "new_key", sessions_added: 0, sessions_grown: 0 }]
        : [];
    case "rename_this_pc":
      thisPc = { ...thisPc, name: String(args.name).trim().slice(0, DEVICE_NAME_MAX_CHARS) || thisPc.name };
      return thisPc;
    case "unlock_ledger_key":
      if (params.has("stayslocked")) throw { kind: "locked", message: "The credential store of this PC is locked." };
      thisPc = { ...thisPc, key: "ready" };
      return thisPc;
    case "sign_with_new_key":
      thisPc = { ...thisPc, key: "ready", ledger: { ...thisPc.ledger, key_id: "9a1e".padEnd(64, "0") } };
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
      const list: SessionList = {
        sessions,
        games: estimateGameTotals(sessions, Number(args.recentDays)),
        launchers: estimateLauncherTimes(sessions, allGames),
        unchecked: [],
        copies: foldedCopies,
        unshown_copies: [],
        own_copies: {},
        corrects: correctedCopies,
        before: estimatePlayBefore(
          sessions,
          sessions,
          Object.fromEntries(earlierPlaytime.map((entry) => [entry.game_id, entry.earlier_ms])),
        ),
        milestones: estimateMilestones(
          sessions,
          Object.fromEntries(earlierPlaytime.map((entry) => [entry.game_id, entry.earlier_ms])),
          Date.now(),
          statusChanges,
          Object.fromEntries(earlierPlaytime.map((entry) => [entry.game_id, entry.last_played_at])),
        ),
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
      // What the preview showed, as the core keeps.
      const kept = trimmed(session.id, String(args.endedAt), (args.offsetMs as number | null) ?? null);
      const removed = session.record_runtime_ms - kept.runtime_ms;
      const idleCut = Math.min(removed, session.record_idle_ms);
      return correct(
        session,
        {
          ended_at_wall: iso(newEnd),
          record_runtime_ms: session.record_runtime_ms - removed,
          record_active_ms: session.record_active_ms - Math.min(removed - idleCut, session.record_active_ms),
          record_idle_ms: session.record_idle_ms - idleCut,
        },
        String(args.reason),
      );
    }
    case "discard_session": {
      const session = allSessions.find((candidate) => candidate.id === args.sessionId);
      if (!session?.ended_at_wall) throw new Error("a running session cannot be corrected");
      return correct(
        session,
        { ended_at_wall: session.ended_at_wall, record_runtime_ms: 0, record_active_ms: 0, record_idle_ms: 0 },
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
      return PHONE ? "a new download from the website" : null;
    case "open_log_folder":
    case "open_privacy_settings":
    case "save_logs":
      return null;
    case "newer_release":
      // A phone learns of a newer version from the website.
      return PHONE ? "0.9.0" : null;
    case "get_start_notice":
      return mockStart.notice();
    case "start_from_backup":
      return mockStart.restore();
    case "usage_access":
      return mockPhone.access();
    case "open_usage_access":
      return mockPhone.openAccess();
    case "read_usage":
      return mockPhone.read();
    case "hide_clock_guess":
      return mockPhone.hideGuess();
    case "pauses_when_unused":
      // So the layout checks measure the line that says so.
      return params.get("pausing") !== "0";
    case "may_reach_server":
    case "allow_server":
      return true;
    // So the layout checks measure the line that asks for Nearby devices, and Allow leads to Android's settings.
    case "may_reach_home":
    case "allow_home":
      return params.get("nearby") === "1";
    case "open_app_settings":
    case "trust_server_certificate":
      return null;
    // The notices the sample UI carries, as a phone build reads its own from the core.
    case "android_notices":
      return fetch("/third-party-notices.txt").then((response) =>
        response.ok ? response.text() : Promise.reject(new Error(String(response.status))),
      );
    case "list_phone_apps":
      return mockPhone.apps();
    case "add_phone_games":
      return mockPhone.add(args.apps as { package: string; label: string }[]);
    case "session_screenshots":
      return mockScreenshots(Array.isArray(args.sessionIds) ? args.sessionIds.map(String) : []);
    case "steam_screenshot":
      return `${ASSETS}shots/${String(args.file)}`;
    case "get_notable_events_for_game": {
      const ids = new Set(shownSessions().filter((session) => session.game_id === args.gameId).map((session) => session.id));
      return events.filter((event) => ids.has(event.session_id) && event.event_type !== "heartbeat");
    }
    case "get_notable_events_for_sessions": {
      const ids = new Set(Array.isArray(args.sessionIds) ? args.sessionIds.map(String) : []);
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
        allGames,
        setBackMs(),
        foldedCopies,
        correctedCopies,
      );
    case "get_year_play":
      return estimateYearPlay(sessionsNow(), Number(args.year), Date.now(), allGames);
    case "get_month_play":
      return estimateMonthPlay(
        sessionsNow(),
        Number(args.year),
        Number(args.month),
        Date.now(),
        allGames,
        Object.fromEntries(earlierPlaytime.map((entry) => [entry.game_id, entry.earlier_ms])),
      );
    case "get_all_time_play":
      return estimateAllTimePlay(sessionsNow(), Date.now(), allGames);
    case "get_launcher_play":
      return estimateAllTimePlay(sessionsNow(), Date.now(), allGames).launchers;
    case "get_recent_play":
      return estimateRecentPlay(sessionsNow(), Number(args.days));
    case "get_first_play":
      return (
        shownSessions()
          .filter((session) => args.gameId == null || session.game_id === args.gameId)
          .map((session) => session.started_at_wall)
          .sort()[0] ?? null
      );
    case "get_steps_aside_hint":
      return null;

    case "list_settings":
      return [
        { key: "idle_threshold_seconds", value: "300", updated_at: iso(now) },
        // ?whatsnew=1: just updated from an older version.
        { key: "whats_new_seen", value: params.has("whatsnew") ? "0.7.1" : "0.8.0", updated_at: iso(now) },
        ...(cloudBackupSetting === null ? [] : [{ key: "cloud_backup", value: cloudBackupSetting, updated_at: iso(now) }]),
        ...(cloudServerSetting === null ? [] : [{ key: "cloud_server", value: cloudServerSetting, updated_at: iso(now) }]),
        ...(monthRecapPutAwaySetting === null
          ? []
          : [{ key: "month_recap_put_away", value: monthRecapPutAwaySetting, updated_at: iso(now) }]),
        ...[...appearanceValues].map(([key, value]) => ({ key, value, updated_at: iso(now) })),
      ];
    case "get_tracking_diagnostics":
      // A Mac build answers as the core on a Mac, which reads controllers through GameController.
      return MAC
        ? { platform: "macos", arch: "aarch64", running: true, foreground_detection: "macos_system", idle_detection: "macos_input", controller_detection: "game_controller", controllers_connected: 1, poll_interval_seconds: 5 }
        : { platform: "windows", arch: "x86_64", running: true, foreground_detection: "win32_api", idle_detection: "win32_api", controller_detection: "xinput_hid", controllers_connected: 1, poll_interval_seconds: 5 };
    case "check_cloud_server": {
      if (params.get("server") === "missing") throw { kind: "cloud", message: "no Vaultime server answers at that address." };
      const typed = String(args.address).trim().replace(/\/+$/, "");
      return {
        address: typed.includes("://") ? typed : `https://${typed}`,
        signups_open: params.get("signup") !== "closed",
        signup_code_required: mockCodeRequired,
      };
    }
    case "tray_status":
      return "shown";
    case "login_item":
      return "on";
    case "protect_window":
      return args.protected;
    // The sample window shows at once, so it waits for no page.
    case "window_show_waiting":
      return null;
    case "window_painted":
      return null;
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
      awayTimer = { game_id: args.gameId as string, started_at: iso(Date.now()), length_known: true };
      return awayTimer;
    case "clear_away_timer":
      awayTimer = null;
      return null;
    case "save_away_play": {
      if (!awayTimer) throw { kind: "invalid", message: "the timer has stopped already" };
      const saved = addManual(
        String(args.gameId),
        String(args.startedAt),
        Number(args.runtimeMs),
        String(args.reason ?? ""),
        typeof args.launcher === "string" ? args.launcher : null,
      );
      awayTimer = null;
      return saved;
    }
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
      return {
        games: autoDiscover === "1" && !foundOffered ? [...foundAtStart, ...softwareAtStart] : [],
        unpicked: autoDiscover === "1" && !foundOffered ? softwareAtStart.map((game) => game.executable_path) : [],
        added: addedKept ? [] : addedAtStart.filter((found) => allGames.some((game) => game.id === found.game_id)),
      };
    case "keep_added_games":
      addedKept = true;
      return null;
    case "link_added_game":
      return null;
    case "remember_offered_games":
      foundOffered = true;
      return (args.games as unknown[]).length;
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
    case "install_update":
      // An install ends in a restart, which the sample never gets to.
      return new Promise(() => {});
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
      setGameLinks(gameLinks.filter((link) => link.game_id !== args.id && link.linked_game_id !== args.id));
      return true;
    }
    case "scan_game_assets":
      return gameAssets(String(args.gameId));
    case "set_preferred_game_asset":
      preferredCovers.set(String(args.gameId), String(args.assetId));
      return true;
    case "preview_trim":
      return trimmed(String(args.sessionId), String(args.endedAt), (args.offsetMs as number | null) ?? null);
    case "export_local_backup":
      return {
        ...laptopBackup(false),
        backup_id: "this-pc-backup",
        source_device_id: thisPc.device_id,
        backup_path: `${String(args.destinationDir)}\\vaultime-backup-20261117T180000Z`,
      };
    case "cloud_upload": {
      const backup = cloudBackup("backup-3", "Backup", 0, allGames.length, allSessions.length);
      return { backup, payload_summary: backup.metadata_json, artwork_uploaded: 0 };
    }
    default:
      // Everything else answers with an empty result.
      return cmd.startsWith("list_") || cmd.startsWith("get_") ? [] : null;
  }
});
