// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// What the core sends, as cargo test writes it from the Rust types.
import type { ActiveSessions } from "./bindings/ActiveSessions";
import type { AddedGame } from "./bindings/AddedGame";
import type { ArtworkSource } from "./bindings/ArtworkSource";
import type { AutoMerge } from "./bindings/AutoMerge";
import type { ChosenFolder } from "./bindings/ChosenFolder";
import type { AwayTimer } from "./bindings/AwayTimer";
import type { BackupSnapshot } from "./bindings/BackupSnapshot";
import type { ClockGuess } from "./bindings/ClockGuess";
import type { CloudBackupPayloadSummary } from "./bindings/CloudBackupPayloadSummary";
import type { CloudBackupRestoreSummary } from "./bindings/CloudBackupRestoreSummary";
import type { ClaimStatus } from "./bindings/ClaimStatus";
import type { CloudAccount } from "./bindings/CloudAccount";
import type { CloudDevice } from "./bindings/CloudDevice";
import type { CloudPc } from "./bindings/CloudPc";
import type { CloudServerInfo } from "./bindings/CloudServerInfo";
import type { CloudStorage } from "./bindings/CloudStorage";
import type { CreateGameInput } from "./bindings/CreateGameInput";
import type { CropRect } from "./bindings/CropRect";
import type { DayShare } from "./bindings/DayShare";
import type { Device } from "./bindings/Device";
import type { DiscoveredGame } from "./bindings/DiscoveredGame";
import type { EarlierCandidate } from "./bindings/EarlierCandidate";
import type { EarlierClockCheck } from "./bindings/EarlierClockCheck";
import type { EarlierPlaytime } from "./bindings/EarlierPlaytime";
import type { ExportFormat } from "./bindings/ExportFormat";
import type { FolderMatch } from "./bindings/FolderMatch";
import type { FirstPlay } from "./bindings/FirstPlay";
import type { FolderKeyState } from "./bindings/FolderKeyState";
import type { JoinOffer } from "./bindings/JoinOffer";
import type { JoinStep } from "./bindings/JoinStep";
import type { FolderPc } from "./bindings/FolderPc";
import type { FolderStep } from "./bindings/FolderStep";
import type { FolderStorage } from "./bindings/FolderStorage";
import type { Game } from "./bindings/Game";
import type { GameAssetView } from "./bindings/GameAssetView";
import type { GameChoice } from "./bindings/GameChoice";
import type { GameLink } from "./bindings/GameLink";
import type { GameTime } from "./bindings/GameTime";
import type { GameTotals } from "./bindings/GameTotals";
import type { GuessedPlay } from "./bindings/GuessedPlay";
import type { IgnoredProgram } from "./bindings/IgnoredProgram";
import type { JournalDayPlay } from "./bindings/JournalDayPlay";
import type { LauncherPlay } from "./bindings/LauncherPlay";
import type { LauncherTime } from "./bindings/LauncherTime";
import type { LedgerKeyState } from "./bindings/LedgerKeyState";
import type { LedgerReport } from "./bindings/LedgerReport";
import type { LinkEnd } from "./bindings/LinkEnd";
import type { LinkPreview } from "./bindings/LinkPreview";
import type { LinkStatus } from "./bindings/LinkStatus";
import type { LocalBackupSummary } from "./bindings/LocalBackupSummary";
import type { LoginItem } from "./bindings/LoginItem";
import type { MergeConflict } from "./bindings/MergeConflict";
import type { MergeGame } from "./bindings/MergeGame";
import type { MergePreview } from "./bindings/MergePreview";
import type { MergeSummary } from "./bindings/MergeSummary";
import type { MonthPlay } from "./bindings/MonthPlay";
import type { NewGames } from "./bindings/NewGames";
import type { NewRecoveryKey } from "./bindings/NewRecoveryKey";
import type { NotableEvent } from "./bindings/NotableEvent";
import type { OldAccount } from "./bindings/OldAccount";
import type { OpenedLink } from "./bindings/OpenedLink";
import type { OwnCopy } from "./bindings/OwnCopy";
import type { PlayBefore } from "./bindings/PlayBefore";
import type { GameMilestones } from "./bindings/GameMilestones";
import type { Milestone } from "./bindings/Milestone";
import type { MilestoneWhat } from "./bindings/MilestoneWhat";
import type { NextHourMark } from "./bindings/NextHourMark";
import type { OpenedPairing } from "./bindings/OpenedPairing";
import type { PairedDevice } from "./bindings/PairedDevice";
import type { PairedRemoved } from "./bindings/PairedRemoved";
import type { PairedRole } from "./bindings/PairedRole";
import type { PairedSync } from "./bindings/PairedSync";
import type { PairingEnd } from "./bindings/PairingEnd";
import type { PairingStatus } from "./bindings/PairingStatus";
import type { PcTakeover } from "./bindings/PcTakeover";
import type { PhoneApp } from "./bindings/PhoneApp";
import type { PlayBucket } from "./bindings/PlayBucket";
import type { PlayRun } from "./bindings/PlayRun";
import type { PeriodPlay } from "./bindings/PeriodPlay";
import type { PlayTotal } from "./bindings/PlayTotal";
import type { RecentPlay } from "./bindings/RecentPlay";
import type { RunPiece } from "./bindings/RunPiece";
import type { SameGame } from "./bindings/SameGame";
import type { Screenshot } from "./bindings/Screenshot";
import type { SeenGame } from "./bindings/SeenGame";
import type { Session } from "./bindings/Session";
import type { SessionEvent } from "./bindings/SessionEvent";
import type { SessionList } from "./bindings/SessionList";
import type { SessionNote } from "./bindings/SessionNote";
import type { SessionScreenshots } from "./bindings/SessionScreenshots";
import type { Setting } from "./bindings/Setting";
import type { SharedPlay } from "./bindings/SharedPlay";
import type { PendingKind } from "./bindings/PendingKind";
import type { PendingStep } from "./bindings/PendingStep";
import type { ShownKey } from "./bindings/ShownKey";
import type { SideBySideGroup } from "./bindings/SideBySideGroup";
import type { StartNotice } from "./bindings/StartNotice";
import type { SteamPlaytimePreview } from "./bindings/SteamPlaytimePreview";
import type { StepsAsideHint } from "./bindings/StepsAsideHint";
import type { Streak } from "./bindings/Streak";
import type { StripPart } from "./bindings/StripPart";
import type { TopGame } from "./bindings/TopGame";
import type { ThisPc } from "./bindings/ThisPc";
import type { TrackingDiagnostics } from "./bindings/TrackingDiagnostics";
import type { TrayStatus } from "./bindings/TrayStatus";
import type { TrimPreview } from "./bindings/TrimPreview";
import type { UpdateGameInput } from "./bindings/UpdateGameInput";
import type { UpdateStep } from "./bindings/UpdateStep";
import type { UsageRead } from "./bindings/UsageRead";
import type { WaitingPlay } from "./bindings/WaitingPlay";
import type { WindowLook } from "./bindings/WindowLook";
import type { WindowWait } from "./bindings/WindowWait";
import type { YearPlay } from "./bindings/YearPlay";
import type { CloudBackupRecord as CloudBackupRecordRow } from "./bindings/CloudBackupRecord";
import type { CloudBackupRestoreResult as CloudBackupRestoreResultRow } from "./bindings/CloudBackupRestoreResult";
import type { CloudBackupUploadResult as CloudBackupUploadResultRow } from "./bindings/CloudBackupUploadResult";
import type { GameStatusChange as GameStatusChangeRow } from "./bindings/GameStatusChange";
import type { JournalWeekPlay as JournalWeekPlayRow } from "./bindings/JournalWeekPlay";
import type { WeekStatusChange as WeekStatusChangeRow } from "./bindings/WeekStatusChange";
import type { WindowPresetView as WindowPresetViewRow } from "./bindings/WindowPresetView";
import type { WindowSizeState as WindowSizeStateRow } from "./bindings/WindowSizeState";
export type { ActiveSessions, AddedGame, ArtworkSource, AutoMerge, AwayTimer, BackupSnapshot, ChosenFolder, ClaimStatus, ClockGuess, CloudAccount, CloudBackupPayloadSummary, CloudBackupRestoreSummary, CloudDevice, CloudPc, CloudServerInfo, CloudStorage, CreateGameInput, CropRect, DayShare, Device, DiscoveredGame, EarlierCandidate, EarlierClockCheck, EarlierPlaytime, ExportFormat, FirstPlay, FolderKeyState, FolderMatch, FolderPc, FolderStep, FolderStorage, Game, GameAssetView, GameChoice, GameLink, GameMilestones, GameTime, GameTotals, GuessedPlay, IgnoredProgram, JoinOffer, JoinStep, JournalDayPlay, LauncherPlay, LauncherTime, LedgerKeyState, LedgerReport, LinkEnd, LinkPreview, LinkStatus, LocalBackupSummary, LoginItem, MergeConflict, MergeGame, MergePreview, MergeSummary, Milestone, MilestoneWhat, MonthPlay, NewGames, NewRecoveryKey, NextHourMark, NotableEvent, OldAccount, OpenedLink, OpenedPairing, OwnCopy, PairedDevice, PairedRemoved, PairedRole, PairedSync, PairingEnd, PairingStatus, PcTakeover, PendingKind, PendingStep, PeriodPlay, PhoneApp, PlayBefore, PlayBucket, PlayRun, PlayTotal, RecentPlay, RunPiece, SameGame, Screenshot, SeenGame, Session, SessionEvent, SessionList, SessionNote, SessionScreenshots, Setting, SharedPlay, ShownKey, SideBySideGroup, StartNotice, SteamPlaytimePreview, StepsAsideHint, Streak, StripPart, ThisPc, TopGame, TrackingDiagnostics, TrayStatus, TrimPreview, UpdateGameInput, UpdateStep, UsageRead, WaitingPlay, WindowLook, WindowWait, YearPlay };

/**
 * The summary a backup on the server carries as its PC wrote it, so older ones lack newer fields. One whose
 * summary does not open, or whose metadata the server cleared, names at most its PC.
 */
export interface CloudBackupMetadata extends Partial<Omit<CloudBackupPayloadSummary, "artwork_bytes">> {
  /** Tells whether a backup key opens this backup. */
  key_check?: string;
  /** Artwork the backup restores, stored once for all backups. */
  artwork_bytes?: number;
}

/** A backup on the server, with the summary its PC wrote. */
export interface CloudBackupRecord extends Omit<CloudBackupRecordRow, "metadata_json"> {
  metadata_json: CloudBackupMetadata | null;
}

export interface CloudBackupRestoreResult extends Omit<CloudBackupRestoreResultRow, "backup"> {
  backup: CloudBackupRecord;
}

export interface CloudBackupUploadResult extends Omit<CloudBackupUploadResultRow, "backup"> {
  backup: CloudBackupRecord;
}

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

/** A window size preset, by the names the pages know. */
export interface WindowPresetView extends Omit<WindowPresetViewRow, "name"> {
  name: Exclude<WindowSizeChoice, "free">;
}

/** The window size picked on this PC, by the names the pages know. */
export interface WindowSizeState extends Omit<WindowSizeStateRow, "choice" | "applied" | "presets"> {
  choice: WindowSizeChoice;
  applied: WindowSizeChoice;
  presets: WindowPresetView[];
}

/** A window size preset or `free`, see `WINDOW_PRESETS` in constants.rs. */
export type WindowSizeChoice = "compact" | "standard" | "large" | "extra_large" | "free";

/** Kinds of failure the core reports. Same as `VaultimeError::kind` in error.rs. */
export type CoreErrorKind =
  | "database"
  | "backup"
  | "tracking"
  | "integrity"
  | "asset"
  | "cloud"
  | "offline"
  | "signed_out"
  | "writer_moved"
  | "untrusted_certificate"
  | "not_found"
  | "busy"
  | "locked"
  | "invalid"
  | "pick_left";

/** How a failed command of the core reaches the page. */
export interface CoreError {
  kind: CoreErrorKind;
  message: string;
  /** For `untrusted_certificate`, the server's own certificate for the player to compare. */
  fingerprint?: string;
  /** For `untrusted_certificate`, whether the player trusted another certificate for the address before. */
  changed?: boolean;
}

/** Where a game stands for the player. */
export type GameStatus = "backlog" | "playing" | "on_hold" | "finished" | "dropped";


