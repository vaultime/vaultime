// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ArtTint } from "@/lib/game-tint";

// What the core sends, as cargo test writes it from the Rust types.
import type { BackupSnapshot } from "./bindings/BackupSnapshot";
import type { CropRect } from "./bindings/CropRect";
import type { DayShare } from "./bindings/DayShare";
import type { Device } from "./bindings/Device";
import type { EarlierPlaytime } from "./bindings/EarlierPlaytime";
import type { Game } from "./bindings/Game";
import type { GameTime } from "./bindings/GameTime";
import type { GameTotals } from "./bindings/GameTotals";
import type { JournalDayPlay } from "./bindings/JournalDayPlay";
import type { LauncherPlay } from "./bindings/LauncherPlay";
import type { LauncherTime } from "./bindings/LauncherTime";
import type { PlayBucket } from "./bindings/PlayBucket";
import type { PlayRun } from "./bindings/PlayRun";
import type { PlayTotal } from "./bindings/PlayTotal";
import type { RecentPlay } from "./bindings/RecentPlay";
import type { RunPiece } from "./bindings/RunPiece";
import type { Session } from "./bindings/Session";
import type { SessionEvent } from "./bindings/SessionEvent";
import type { SessionNote } from "./bindings/SessionNote";
import type { Setting } from "./bindings/Setting";
import type { SideBySideGroup } from "./bindings/SideBySideGroup";
import type { StepsAsideHint } from "./bindings/StepsAsideHint";
import type { Streak } from "./bindings/Streak";
import type { StripPart } from "./bindings/StripPart";
import type { YearPlay } from "./bindings/YearPlay";
import type { GameStatusChange as GameStatusChangeRow } from "./bindings/GameStatusChange";
import type { JournalWeekPlay as JournalWeekPlayRow } from "./bindings/JournalWeekPlay";
import type { WeekStatusChange as WeekStatusChangeRow } from "./bindings/WeekStatusChange";
export type { BackupSnapshot, CropRect, DayShare, Device, EarlierPlaytime, Game, GameTime, GameTotals, JournalDayPlay, LauncherPlay, LauncherTime, PlayBucket, PlayRun, PlayTotal, RecentPlay, RunPiece, Session, SessionEvent, SessionNote, Setting, SideBySideGroup, StepsAsideHint, Streak, StripPart, YearPlay };

/** A game's status from a moment on, with the statuses the core writes. */
export interface GameStatusChange extends Omit<GameStatusChangeRow, "status"> {
  status: GameStatus | "none";
}

/** The week of the journal, with the statuses the core writes. */
export interface JournalWeekPlay extends Omit<JournalWeekPlayRow, "status_changes"> {
  status_changes: WeekStatusChange[];
}

/** A status a game took in the week, with the statuses the core writes. */
export interface WeekStatusChange extends Omit<WeekStatusChangeRow, "status"> {
  status: GameStatus;
}

/** Mirrors the Rust `CreateGame` struct. */
export interface CreateGameInput {
  title: string;
  executable_path?: string | null;
  install_folder?: string | null;
  launcher_source?: string | null;
}

/** Mirrors the Rust `UpdateGame` struct. */
export interface UpdateGameInput {
  title?: string | null;
  executable_path?: string | null;
  install_folder?: string | null;
  launcher_source?: string | null;
  is_hidden?: boolean | null;
}

/** A program the player said is no game. Mirrors the Rust `IgnoredProgram`. */
export interface IgnoredProgram {
  path_key: string;
  path: string;
  title: string;
  ignored_at: string;
}

/** What the ledgers say about the history as a whole. */
export interface LedgerReport {
  /** This PC's public key in hex, which names its ledger. */
  key_id: string;
  /** When this PC's ledger began, if it has. */
  began_at: string | null;
  /** Entries in this PC's ledger. */
  entries: number;
  /** Sessions that this PC's ledger covers. */
  covered_sessions: number;
  /** Sessions this PC's ledger names that are gone without a note that the player removed them. */
  missing_sessions: number;
  /** Whether this PC's ledger fails its check. */
  broken: boolean;
}

/** A game that counts as another one: another install here, or a game of another PC. */
export interface GameLink {
  game_id: string;
  /** Its own title, on its PC or for its install. */
  title: string;
  /** Null for another install on this PC. */
  origin_device_id: string | null;
  linked_game_id: string;
  launcher_source: string | null;
  executable_path: string | null;
  install_folder: string | null;
}

/** A game that comes with merged sessions. */
export interface MergeGame {
  game_id: string;
  title: string;
  launcher_source: string | null;
  sessions: number;
  runtime_ms: number;
  /** The game of this PC it most likely is. */
  suggested_game_id: string | null;
  /** `launcher` for the same launcher id, `title` for the same title. */
  suggested_because: "launcher" | "title" | null;
  /** The game it counts as on its PC, which it follows here without a choice of its own. */
  counts_as: string | null;
  counts_as_title: string | null;
}

/** A session that stays as it is here. */
export interface MergeConflict {
  session_id: string;
  game_title: string;
  started_at_wall: string;
  reason: "changed_on_both" | "update_fails_check";
}

/** What merging another PC's backup would bring in. */
export interface MergePreview {
  backup_path: string;
  backup_created_at: string;
  device_id: string;
  device_name: string | null;
  new_sessions: number;
  grown_sessions: number;
  already_here: number;
  newer_here: number;
  removed_here: number;
  running_there: number;
  /** Sessions that come in unvouched, as they fail their check there too. */
  failing: number;
  /** A ledger in the backup claims to be that PC with a key this PC does not trust for it. */
  unknown_keys: boolean;
  /** This PC has never seen that PC, so its ledgers are taken at their word. */
  first_merge: boolean;
  /** Sessions here that came in unvouched and pass their check now. */
  vouched_now: number;
  /** Sessions this PC recorded before it was set up again that fail their check there, so they stay out. */
  own_failing: number;
  /** Sessions added by hand here that overlap sessions that come in. */
  overlapping_manual: number;
  conflicts: MergeConflict[];
  games: MergeGame[];
}

/** The player's choice for a game that comes along. */
export interface GameChoice {
  game_id: string;
  linked_game_id: string | null;
}

export interface MergeSummary {
  device_id: string;
  device_name: string | null;
  sessions_added: number;
  sessions_grown: number;
  /** Sessions here this PC vouches for now. */
  sessions_vouched: number;
  failing: number;
  games_added: number;
  games_linked: number;
  /** The backup saved just before, which a restore can go back to. */
  safety_backup_path: string | null;
}

/** This PC: its name and what the ledgers say about the history. */
export interface ThisPc {
  device_id: string;
  name: string;
  ledger: LedgerReport;
  /** No history of its own yet, so restoring a backup of another PC can make it continue as that PC. */
  fresh: boolean;
}

/** Mirrors the Rust `Takeover` struct: the PC this one continues as after a restore. */
export interface PcTakeover {
  device_id: string;
  name: string | null;
}

/** A Steam screenshot taken during a session. Mirrors the Rust `Screenshot` struct. */
export interface Screenshot {
  app_id: string;
  /** File name in Steam's folder for the app, which `getSteamScreenshot` takes. */
  file: string;
  taken_at_ms: number;
  width: number;
  height: number;
  /** Steam's small copy as a data URL. */
  thumbnail: string | null;
}

/** The Steam screenshots of one session, oldest first. Mirrors the Rust `SessionScreenshots` struct. */
export interface SessionScreenshots {
  session_id: string;
  /** Every screenshot taken in the session, of which `shots` holds the first. */
  total: number;
  shots: Screenshot[];
}

/** Every session, each game's totals of them and the time each launcher's copies of a game recorded. */
export interface SessionList {
  sessions: Session[];
  games: GameTotals[];
  launchers: LauncherTime[];
  /** Sessions whose chain the core has not checked yet, with their stored status. */
  unchecked: string[];
}

/** This PC's running sessions and today's play. Mirrors the Rust `ActiveSessions` struct. */
export interface ActiveSessions {
  sessions: Session[];
  /** Clock time with a game running today, as the journal counts it. */
  played_today_ms: number;
  /** When the tracker counted each session's times, in Unix milliseconds, by session id. */
  counted_at_ms: Record<string, number>;
  /** The revision of the library, which the page reloads when it moved. */
  revision: number;
}

/** What a trim would leave of a session. Mirrors the Rust `TrimPreview` struct. */
export interface TrimPreview {
  runtime_ms: number;
  active_ms: number;
  idle_ms: number;
}

/** Mirrors the Rust `ExportFormat` enum. */
export type ExportFormat = "csv" | "json";

/** A window size preset or `free`, see `WINDOW_PRESETS` in constants.rs. */
export type WindowSizeChoice = "compact" | "standard" | "large" | "extra_large" | "free";

/** Where closing the window leaves Vaultime: in the tray, minimized on a desktop without tray icons, or quit. */
export type TrayStatus = "shown" | "hidden" | "none";

/** Mirrors the Rust `WindowPresetView` struct. */
export interface WindowPresetView {
  name: Exclude<WindowSizeChoice, "free">;
  width: number;
  height: number;
  /** Whether the window fits the screen it is on at this size. */
  fits: boolean;
}

/** Mirrors the Rust `WindowLook` struct. Each color is `#rrggbb`. */
export interface WindowLook {
  /** The mode the player chose, which the title bar follows. */
  theme: "dark" | "light" | "system";
  /** Accent of the logo in the tray. */
  iconAccent: string;
  titleBar: string;
  titleText: string;
  border: string;
}

/** Mirrors the Rust `WindowSizeState` struct. */
export interface WindowSizeState {
  choice: WindowSizeChoice;
  /** What the window uses, a smaller preset or `free` when the choice does not fit this screen. */
  applied: WindowSizeChoice;
  presets: WindowPresetView[];
}

/** Runtime tracking capabilities reported by the core. */
export interface TrackingDiagnostics {
  platform: string;
  running: boolean;
  foreground_detection: string;
  idle_detection: string;
  controller_detection: string;
  controllers_connected: number;
  poll_interval_seconds: number;
}

/** Kinds of failure the core reports. Same as `VaultimeError::kind` in error.rs. */
export type CoreErrorKind =
  | "database"
  | "backup"
  | "tracking"
  | "integrity"
  | "asset"
  | "cloud"
  | "offline"
  | "not_found"
  | "busy"
  | "invalid";

/** How a failed command of the core reaches the page. */
export interface CoreError {
  kind: CoreErrorKind;
  message: string;
}

/** Summary returned by local backup export/import/inspection commands. */
export interface LocalBackupSummary {
  backup_id: string;
  backup_version: number;
  created_at: string;
  app_version: string;
  source_device_id: string;
  overall_checksum: string;
  games_count: number;
  sessions_count: number;
  assets_count: number;
  asset_file_count: number;
  backup_path: string;
  restart_required: boolean;
  /** The PC this one continues as once it restores the backup, or did restore it. */
  continues_as?: PcTakeover | null;
}

/** A program from the game folders that ran in front for a while, which Discover offers to add. */
export interface SeenGame extends DiscoveredGame {
  /** How long it had the foreground, over every run of Vaultime. */
  front_seconds: number;
}

/** The timer running for play away from this PC. */
export interface AwayTimer {
  game_id: string;
  started_at: string;
}

/** A game candidate found during auto-discovery. */
export interface DiscoveredGame {
  title: string;
  executable_path: string;
  install_folder: string | null;
  source: string;
  source_id: string | null;
  already_added: boolean;
  /** The library game it is most likely another install of. Adding it links the two unless this is cleared. */
  same_game?: SameGame | null;
}

/** A library game a discovered game seems to be another install of. */
export interface SameGame {
  /** The game the library shows. */
  game_id: string;
  title: string;
  /** The launcher of the install that matched. */
  launcher_source: string | null;
}

/** Games the look at start found that the player was never shown. */
export interface NewGames {
  games: DiscoveredGame[];
  /** True when discovery showed games on this PC before, so these are new since then. */
  since_last: boolean;
}

/** An image opened in the crop dialog. */
export interface ArtworkSource {
  /** The image, scaled down for the dialog. */
  preview_data_url: string;
  /** What fills the cover where the image does not reach. */
  backdrop_data_url: string;
  /** Size of the full image in pixels. */
  width: number;
  height: number;
  /** False when the original file is gone or changed and the cover in use stands in. */
  from_original: boolean;
  /** The crop in use, when it was cut from this same image. */
  crop: CropRect | null;
}

/** Artwork entry with where the window loads it from. */
export interface GameAssetView {
  id: string;
  game_id: string;
  asset_type: string;
  source: string;
  file_path: string;
  cache_path: string | null;
  hash: string | null;
  created_at: string;
  /** The cached image from the app's art scheme, null without one. */
  image_url: string | null;
  /** Its thumbnail for tiles and lists, or the image where it is small. */
  thumb_url: string | null;
  /** The colors of the image, worked out for the covers of the library. */
  tint: ArtTint | null;
  is_preferred: boolean;
}

interface CloudAuthUser {
  id: string;
  email: string;
}

export interface CloudAuthSession {
  access_token: string;
  refresh_token: string;
  expires_at: string;
  refresh_expires_at: string;
  user: CloudAuthUser;
  /** The server that handed out the session, without a trailing slash. */
  server: string;
}

/** A Vaultime server the player set up, as its health check describes it. */
export interface CloudServerInfo {
  /** The address requests go to, without a trailing slash. */
  address: string;
  signups_open: boolean;
  /** Whether a new account needs the code the operator set. */
  signup_code_required: boolean;
}

/** What came back for a cloud request the core sent. */
export type CloudReply =
  | { kind: "answer"; status: number; body: unknown }
  | { kind: "timed_out" }
  | { kind: "unreachable" };

export interface CloudDevice {
  id: string;
  client_device_id: string;
  /** The name the PC gave itself, its own sealed one once opened, else a label of its platform. */
  device_name: string;
  platform: string;
  app_version: string;
  /** The PC's name sealed with the backup key. Servers and apps before 0.7 keep none. */
  sealed_name?: string | null;
  registered_at: string;
  last_seen_at: string;
}

interface CloudBackupPayloadSummary {
  local_backup_id: string;
  backup_version: number;
  created_at: string;
  app_version: string;
  source_device_id: string;
  overall_checksum: string;
  games_count: number;
  sessions_count: number;
  assets_count: number;
  asset_file_count: number;
  archive_format: string;
  encryption: string;
  archive_checksum: string;
  archive_size_bytes: number;
  /** Tells whether a backup key opens this backup. */
  key_check?: string;
  /** Artwork the backup restores, stored once for all backups. */
  artwork_bytes?: number;
}

/** Where a game stands for the player. */
export type GameStatus = "backlog" | "playing" | "finished" | "dropped";

/**
 * What the tracker makes of a game's install folder: whether any game program
 * in it counts too, or not as it is a whole drive or share. Mirrors the Rust `FolderMatch`.
 */
export type FolderMatch = "unused" | "counts" | "refused";

/** A library game and the playtime Steam counted for it. */
export interface EarlierCandidate {
  game_id: string;
  title: string;
  launcher_minutes: number;
  tracked_before_ms: number;
  earlier_ms: number;
  last_played_at: string | null;
}

export interface SteamPlaytimePreview {
  /** Whether a Steam install with playtime was found at all. */
  found: boolean;
  account: string | null;
  games: EarlierCandidate[];
}

/** Cloud space of the signed in account. */
export interface CloudStorage {
  backup_bytes: number;
  artwork_bytes: number;
  limit_bytes: number;
}

export interface CloudBackupRecord {
  id: string;
  label: string | null;
  storage_key: string;
  checksum: string;
  size_bytes: number;
  backup_created_at: string;
  uploaded_at: string;
  status: string;
  client_device_id: string | null;
  metadata_json: CloudBackupPayloadSummary | null;
}

/** The newest cloud backup of another PC of the account. */
export interface CloudPc {
  device_id: string;
  /** Its name, sealed with the backup key in the backup, or as this PC knows it. */
  name: string | null;
  backup_id: string;
  backup_created_at: string;
  sessions_count: number;
  /** Whether this PC merged it before, so its newer backups come in by themselves. */
  merged_before: boolean;
  /** Whether the backup is newer than the last one merged here. */
  newer: boolean;
}

/** What an automatic merge did with a PC: merged, or why it waits for the player. */
export interface AutoMerge {
  device_id: string;
  name: string | null;
  backup_id: string;
  outcome: "merged" | "new_key" | "failing" | "error";
  sessions_added: number;
  sessions_grown: number;
}

/** The newest backup of a PC in the sync folder. */
export interface FolderPc {
  device_id: string;
  /** Its name from its folder, or as this PC knows it. */
  name: string | null;
  backup_id: string;
  backup_created_at: string;
  sessions_count: number;
  /** Whether the folder is this PC's own. */
  this_pc: boolean;
  /** Whether this PC merged it before, so its newer backups come in by themselves. */
  merged_before: boolean;
  /** Whether the backup is newer than the last one merged here. */
  newer: boolean;
}

export interface CloudBackupUploadResult {
  backup: CloudBackupRecord;
  payload_summary: CloudBackupPayloadSummary;
  /** Artwork files that were new to the server. */
  artwork_uploaded: number;
}

interface CloudBackupRestoreSummary {
  created_at: string;
  source_device_id: string;
  overall_checksum: string;
  games_count: number;
  sessions_count: number;
  assets_count: number;
  asset_file_count: number;
  restart_required: boolean;
  /** The PC this one continues as after the restore, if it took one over. */
  continues_as?: PcTakeover | null;
}

export interface CloudBackupRestoreResult {
  backup: CloudBackupRecord;
  restored_summary: CloudBackupRestoreSummary;
}
