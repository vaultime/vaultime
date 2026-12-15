// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  ActiveSessions,
  ArtworkSource,
  AutoMerge,
  ChosenFolder,
  NewRecoveryKey,
  BackupSnapshot,
  ClaimStatus,
  CloudAccount,
  CloudBackupRecord,
  CloudBackupRestoreResult,
  CloudBackupUploadResult,
  CloudDevice,
  CloudPc,
  CloudServerInfo,
  CloudStorage,
  FolderKeyState,
  FolderPc,
  FolderStep,
  JoinOffer,
  JoinStep,
  AwayTimer,
  SeenGame,
  CreateGameInput,
  CropRect,
  Device,
  DiscoveredGame,
  EarlierPlaytime,
  ExportFormat,
  FolderMatch,
  Game,
  GameAssetView,
  GameChoice,
  GameLink,
  GameStatus,
  GameStatusChange,
  IgnoredProgram,
  JournalWeekPlay,
  LauncherPlay,
  LinkPreview,
  LinkStatus,
  LocalBackupSummary,
  LoginItem,
  MergePreview,
  MergeSummary,
  MonthPlay,
  NewGames,
  NotableEvent,
  OldAccount,
  OpenedLink,
  PendingKind,
  PendingStep,
  OpenedPairing,
  PairedDevice,
  PairedRole,
  PairedSync,
  PairingStatus,
  PhoneApp,
  PlayBucket,
  PlayTotal,
  RecentPlay,
  Session,
  SessionScreenshots,
  SessionList,
  SessionNote,
  Setting,
  SharedPlay,
  ShownKey,
  StartNotice,
  SteamPlaytimePreview,
  StepsAsideHint,
  ThisPc,
  TrackingDiagnostics,
  TrayStatus,
  TrimPreview,
  UpdateGameInput,
  UpdateStep,
  UsageRead,
  ClockGuess,
  WindowLook,
  WindowSizeChoice,
  WindowSizeState,
  WindowWait,
  YearPlay,
} from "@/lib/types";

/** Whether the core is a development build, with a cloud sign-in of its own. */
export async function isDevelopmentBuild(): Promise<boolean> {
  return invoke<boolean>("is_development_build");
}

/** The id of this PC, stored with its sessions and backups. */
export async function getDeviceId(): Promise<string> {
  return invoke<string>("get_device_id");
}

/** This PC's name and what its ledger says. */
export async function getThisPc(): Promise<ThisPc> {
  return invoke<ThisPc>("get_this_pc");
}

export async function renameThisPc(name: string): Promise<ThisPc> {
  return invoke<ThisPc>("rename_this_pc", { name });
}

/** Reads this PC's ledger key as you asked, which may let the credential store ask to be unlocked, and signs the play that waited for it. */
export async function unlockLedgerKey(): Promise<ThisPc> {
  return invoke<ThisPc>("unlock_ledger_key");
}

/** Lets this PC's ledger go on under a new key while the old one waits for a credential store that lost it or no longer opens. */
export async function signWithNewKey(): Promise<ThisPc> {
  return invoke<ThisPc>("sign_with_new_key");
}

/** Every PC this database knows, this one included. */
export async function listDevices(): Promise<Device[]> {
  return invoke<Device[]>("list_devices");
}

/** Up to when the play of each other device whose backups came in is here, for Home. */
export async function listSharedPlay(): Promise<SharedPlay[]> {
  return invoke<SharedPlay[]>("list_shared_play");
}

export async function listGameLinks(): Promise<GameLink[]> {
  return invoke<GameLink[]>("list_game_links");
}

/** Makes a game of another PC count as a game of this PC, or as itself again with null. */
export async function linkGame(gameId: string, linkedGameId: string | null): Promise<void> {
  return invoke<void>("link_game", { gameId, linkedGameId });
}

/** With `trustNewKeys`, the player vouches that new keys claiming the backup's PC are its own. */
export async function previewMerge(path: string, trustNewKeys = false): Promise<MergePreview> {
  return invoke<MergePreview>("preview_merge", { path, trustNewKeys });
}

export async function mergeBackup(path: string, choices: GameChoice[], trustNewKeys = false): Promise<MergeSummary> {
  return invoke<MergeSummary>("merge_backup", { path, choices, trustNewKeys });
}

/**
 * Trusts the server's own certificate with `fingerprint` for the address
 * the player typed, once they compared it with the one the server shows.
 */
export async function trustServerCertificate(address: string, fingerprint: string): Promise<void> {
  return invoke<void>("trust_server_certificate", { address, fingerprint });
}

/** Checks that a Vaultime server answers at the address the player typed. */
export async function checkCloudServer(address: string): Promise<CloudServerInfo> {
  return invoke<CloudServerInfo>("check_cloud_server", { address });
}

/** Saves a recovery key the page shows to a text file the player picked. Returns where it went. */
export async function cloudSaveRecoveryKey(path: string, recoveryKey: string): Promise<string> {
  return invoke<string>("cloud_save_recovery_key", { path, recoveryKey });
}

/** The account this PC is signed in to, if any. */
/** The account this device is signed in to. Only `unlock`, which the player asked for, lets a locked credential store ask. */
export async function cloudAccount(unlock = false): Promise<CloudAccount | null> {
  return invoke<CloudAccount | null>("cloud_account", { unlock });
}

/** An account of 0.7 this PC is still signed in to, which moves with a new password. */
export async function cloudOldAccount(): Promise<OldAccount | null> {
  return invoke<OldAccount | null>("cloud_old_account");
}

/** The step of the sign-in whose answer got lost, if any. Only `unlock`, which the player asked for, lets a locked credential store ask. */
export async function cloudPending(unlock = false): Promise<PendingStep | null> {
  return invoke<PendingStep | null>("cloud_pending", { unlock });
}

/** Sends the step whose answer got lost again. Returns the recovery key it made, which the page shows once. */
export async function cloudFinish(): Promise<ShownKey | null> {
  return invoke<ShownKey | null>("cloud_finish");
}

/** Sends the step whose answer got lost again when it shows nothing once done, in the background. Returns what it finished. */
export async function cloudFinishQuietly(): Promise<PendingKind | null> {
  return invoke<PendingKind | null>("cloud_finish_quietly");
}

/** Makes an account and signs this PC in. Returns the recovery key, which the page shows once. */
export async function cloudSignUp(
  server: string,
  username: string,
  password: string,
  signupCode: string | null,
): Promise<ShownKey> {
  return invoke<ShownKey>("cloud_sign_up", { server, username, password, signupCode });
}

export async function cloudSignIn(server: string, username: string, password: string): Promise<void> {
  return invoke<void>("cloud_sign_in", { server, username, password });
}

/** Sets a new password with the recovery key and signs this PC in. */
export async function cloudRecover(server: string, username: string, recoveryKey: string, newPassword: string): Promise<void> {
  return invoke<void>("cloud_recover", { server, username, recoveryKey, newPassword });
}

/** Moves the account of 0.7 with a new password, with its backup passphrase where this PC lacks the key. */
export async function cloudMoveOldAccount(
  oldPassword: string,
  newPassword: string,
  oldPassphrase: string | null,
): Promise<ShownKey> {
  return invoke<ShownKey>("cloud_move_old_account", { oldPassword, newPassword, oldPassphrase });
}

export async function cloudChangePassword(current: string, next: string, signOutOthers: boolean): Promise<void> {
  return invoke<void>("cloud_change_password", { current, new: next, signOutOthers });
}

/** Replaces the recovery key, with the current password. Returns the new one, which the page shows once. */
export async function cloudNewRecoveryKey(password: string): Promise<ShownKey> {
  return invoke<ShownKey>("cloud_new_recovery_key", { password });
}

/** Deletes the account and its backups on the server with the current password, and forgets the sign-in. */
export async function cloudDeleteAccount(password: string): Promise<void> {
  return invoke<void>("cloud_delete_account", { password });
}

export async function cloudSignOut(): Promise<void> {
  return invoke<void>("cloud_sign_out");
}

/** Tells the server this PC's name and version again, as after a rename. */
export async function cloudDescribeDevice(): Promise<void> {
  return invoke<void>("cloud_describe_device");
}

// Dialogs that show a secret can overlap, so one closing must not lift the protection another needs.
let windowHolds = 0;
// The last call to the core, which the next waits for, as a phone runs them
// side by side and a release could otherwise land after a later hold.
let lastProtection: Promise<unknown> = Promise.resolve();

/** Asks the core for what the holds want once the call before it ended. */
function sendProtection(): Promise<boolean> {
  const sent = lastProtection.then(() => invoke<boolean>("protect_window", { protected: windowHolds > 0 }));
  lastProtection = sent.catch(() => {});
  return sent;
}

/**
 * Keeps the window out of screenshots, recordings and shared screens while
 * it shows a secret. Every call with true holds the protection until one call
 * with false lets go of it, and the window stays protected while any hold it.
 * Says whether the window is kept out of them now, which Windows and a
 * phone do.
 */
export async function protectWindow(protect: boolean): Promise<boolean> {
  windowHolds = Math.max(0, windowHolds + (protect ? 1 : -1));
  return sendProtection();
}

/**
 * Lets go of a protection the window kept from before the page loaded
 * again, which counts its holds anew. Called once as the page starts.
 */
export function releaseWindowAtStart(): Promise<boolean> {
  return sendProtection();
}

/** The devices this one paired with over the network at home. */
export async function pairingDevices(): Promise<PairedDevice[]> {
  return invoke<PairedDevice[]>("pairing_devices");
}

/** Opens a code for a device to pair with this PC, in place of any open one. */
export async function pairingOpen(): Promise<OpenedPairing> {
  return invoke<OpenedPairing>("pairing_open");
}

/** How the code this PC opened is going, none when none is open. */
export async function pairingStatus(): Promise<PairingStatus | null> {
  return invoke<PairingStatus | null>("pairing_status");
}

/** Lets the device that asks pair with this PC, or turns it away. */
export async function pairingAnswer(allow: boolean): Promise<void> {
  return invoke<void>("pairing_answer", { allow });
}

/** Ends the code this PC opened. */
export async function pairingClose(): Promise<void> {
  return invoke<void>("pairing_close");
}

/** Ends the pairing of `attempt` while this device has not accepted the computer, also one whose join has not begun. False when it pairs anyway. */
export async function pairingCancelJoin(attempt: string): Promise<boolean> {
  return invoke<boolean>("pairing_cancel_join", { attempt });
}

/** Reads a pairing code in a camera frame of grey bytes as base64, `width` a row. */
export async function pairingScanCode(luma: string, width: number): Promise<string | null> {
  return invoke<string | null>("pairing_scan_code", { luma, width });
}

/** Pairs with the computer whose QR code the camera read, once the player lets it in there, as `attempt`. */
export async function pairingJoinScanned(attempt: string, text: string): Promise<PairedDevice> {
  return invoke<PairedDevice>("pairing_join_scanned", { attempt, text });
}

/** Pairs with the computer at `address` by the code the player typed, as `attempt`. */
export async function pairingJoinTyped(attempt: string, address: string, typed: string): Promise<PairedDevice> {
  return invoke<PairedDevice>("pairing_join_typed", { attempt, address, typed });
}

/** Syncs with a computer this device paired with. */
export async function pairingSync(deviceId: string): Promise<PairedSync> {
  return invoke<PairedSync>("pairing_sync", { deviceId });
}

/** Syncs with every computer this device paired with. */
export async function pairingSyncAll(): Promise<PairedSync[]> {
  return invoke<PairedSync[]>("pairing_sync_all");
}

/** Reads this device's pairing key, which may ask to unlock the credential store. */
export async function pairingUnlock(): Promise<void> {
  return invoke<void>("pairing_unlock");
}

/** Ends a pairing on this side, kept until the other side heard it. True when it heard at once. */
export async function pairingRemove(deviceId: string, role: PairedRole): Promise<boolean> {
  return invoke<boolean>("pairing_remove", { deviceId, role });
}

/** Lets go of a pairing that ended, whether or not the other side heard it. */
export async function pairingForget(deviceId: string, role: PairedRole): Promise<void> {
  return invoke<void>("pairing_forget", { deviceId, role });
}

/** What merging the backup a paired device handed over would bring in. */
export async function pairingPreviewMerge(deviceId: string, trustNewKeys = false): Promise<MergePreview> {
  return invoke<MergePreview>("pairing_preview_merge", { deviceId, trustNewKeys });
}

/** Merges the backup a paired device handed over, with the player's choices. */
export async function pairingMerge(deviceId: string, choices: GameChoice[], trustNewKeys = false): Promise<MergeSummary> {
  return invoke<MergeSummary>("pairing_merge", { deviceId, choices, trustNewKeys });
}

/** Lets go of a backup a merge preview put together. */
export async function pairingDiscardMerge(deviceId: string): Promise<void> {
  return invoke<void>("pairing_discard_merge", { deviceId });
}

/** Opens a link for a phone to join this account, as the text of a QR code. */
export async function cloudOpenLink(): Promise<OpenedLink> {
  return invoke<OpenedLink>("cloud_open_link");
}

/** How the link this PC opened is going. */
export async function cloudLinkStatus(): Promise<LinkStatus> {
  return invoke<LinkStatus>("cloud_link_status");
}

/** Lets in the phone that asks, once the player saw the same digits on both. */
export async function cloudApproveLink(): Promise<void> {
  return invoke<void>("cloud_approve_link");
}

export async function cloudCloseLink(): Promise<void> {
  return invoke<void>("cloud_close_link");
}

/** Reads a code in a grey frame of the camera as base64, `width` bytes a row. Null while it shows none. */
export async function cloudScanCode(luma: string, width: number): Promise<LinkPreview | null> {
  return invoke<LinkPreview | null>("cloud_scan_code", { luma, width });
}

/** Joins with the code read last. Returns the digits the PC shows too. */
export async function cloudJoinLink(): Promise<string> {
  return invoke<string>("cloud_join_link");
}

/** Asks for the sign-in the PC let this phone in with. */
export async function cloudClaimLink(): Promise<ClaimStatus> {
  return invoke<ClaimStatus>("cloud_claim_link");
}

/** Every device signed in to the account. */
export async function cloudDevices(): Promise<CloudDevice[]> {
  return invoke<CloudDevice[]>("cloud_devices");
}

/** Signs another device of the account out. */
export async function cloudRemoveDevice(deviceId: string): Promise<void> {
  return invoke<void>("cloud_remove_device", { deviceId });
}

export async function cloudBackups(): Promise<CloudBackupRecord[]> {
  return invoke<CloudBackupRecord[]>("cloud_backups");
}

export async function cloudDeleteBackup(backupId: string): Promise<void> {
  return invoke<void>("cloud_delete_backup", { backupId });
}

export async function cloudStorage(): Promise<CloudStorage> {
  return invoke<CloudStorage>("cloud_storage");
}

export async function cloudUpload(): Promise<CloudBackupUploadResult> {
  return invoke<CloudBackupUploadResult>("cloud_upload");
}

/** With `takeOver`, a fresh install continues as the PC that made the backup. */
export async function cloudRestore(backupId: string, takeOver: boolean): Promise<CloudBackupRestoreResult> {
  return invoke<CloudBackupRestoreResult>("cloud_restore", { backupId, takeOver });
}

/** Uploads the automatic backup when it is on, due and something changed, once a day and on a PC after play too. */
export async function cloudBackUpIfDue(): Promise<CloudBackupUploadResult | null> {
  return invoke<CloudBackupUploadResult | null>("cloud_back_up_if_due");
}

/** Takes this PC's place back from another install that backs up as it. */
export async function cloudReclaimPc(): Promise<void> {
  return invoke<void>("cloud_reclaim_pc");
}

/** The newest cloud backup of every other PC of the account. */
export async function cloudPcs(): Promise<CloudPc[]> {
  return invoke<CloudPc[]>("cloud_pcs");
}

/** What merging another PC's cloud backup would bring in. The backup stays downloaded until merged or discarded. */
export async function cloudPreviewMerge(backupId: string, trustNewKeys: boolean): Promise<MergePreview> {
  return invoke<MergePreview>("cloud_preview_merge", { backupId, trustNewKeys });
}

export async function cloudMerge(backupId: string, choices: GameChoice[], trustNewKeys: boolean): Promise<MergeSummary> {
  return invoke<MergeSummary>("cloud_merge", { backupId, choices, trustNewKeys });
}

/** Lets go of a cloud backup downloaded for a merge that did not happen. */
export async function discardCloudMerge(backupId: string): Promise<void> {
  return invoke<void>("discard_cloud_merge", { backupId });
}

/** Merges the newer backups of the PCs merged here before, as far as they need no choice of the player. */
export async function cloudMergeDue(): Promise<AutoMerge[]> {
  return invoke<AutoMerge[]>("cloud_merge_due");
}

export async function getAppVersion(): Promise<string> {
  return invoke<string>("get_app_version");
}

/** On a phone, what to tell the player before the library shows. */
export async function getStartNotice(): Promise<StartNotice | null> {
  return invoke<StartNotice | null>("get_start_notice");
}

/** On a phone, starts from the newest automatic backup after the database did not open. */
export async function startFromBackup(): Promise<StartNotice | null> {
  return invoke<StartNotice | null>("start_from_backup");
}

/** On a phone, whether the player gave Vaultime usage access. */
export async function usageAccess(): Promise<boolean> {
  return invoke<boolean>("usage_access");
}

/** On a phone, opens the page of Android's settings where usage access is given. */
export async function openUsageAccess(): Promise<void> {
  return invoke<void>("open_usage_access");
}

/** On a phone, opens App info of Vaultime, where Android allows usage access for an app installed from a file. */
export async function openAppInfo(): Promise<void> {
  return invoke<void>("open_app_info");
}

/** On a phone, whether Android pauses Vaultime once it stays unopened for months, which stops the daily copy. */
export async function pausesWhenUnused(): Promise<boolean> {
  return invoke<boolean>("pauses_when_unused");
}

/** On a phone, opens the switch in Android's settings that lets it pause Vaultime. */
export async function openPauseSettings(): Promise<void> {
  return invoke<void>("open_pause_settings");
}

/** On a phone, whether Vaultime may reach the server at `address` without asking the player. */
export async function mayReachServer(address: string): Promise<boolean> {
  return invoke<boolean>("may_reach_server", { address });
}

/**
 * On a phone, asks the player for the network at home when the server at
 * `address` stands there. Says whether Vaultime may reach it now.
 */
export async function allowServer(address: string): Promise<boolean> {
  return invoke<boolean>("allow_server", { address });
}

/** On a phone, whether Vaultime may reach devices at home now, as a sync with a paired computer does. */
export async function mayReachHome(): Promise<boolean> {
  return invoke<boolean>("may_reach_home");
}

/** On a phone, asks the player for the network at home where Android still lets it. Says whether Vaultime may reach it now. */
export async function allowHome(): Promise<boolean> {
  return invoke<boolean>("allow_home");
}

/** On a phone, opens Vaultime's page in Android's settings. */
export async function openAppSettings(): Promise<void> {
  return invoke<void>("open_app_settings");
}

/** On a phone, the third-party notices its build wrote, with the Android libraries the app packs. */
export async function androidNotices(): Promise<string> {
  return invoke<string>("android_notices");
}

/** On a phone, a fresh file named `name` in the app's cache for the core to write. */
export async function stageDocument(name: string): Promise<string> {
  return invoke<string>("stage_document", { name });
}

/**
 * On a phone, copies the staged file at `path` into the document at `uri`
 * the player picked, removes it and says the document's name.
 */
export async function saveDocument(uri: string, path: string): Promise<string> {
  return invoke<string>("save_document", { uri, path });
}

/**
 * On a phone, copies the document at `uri` the player picked into a staged
 * file for the core. A `picture` comes as the core reads one: no larger than
 * it reads, and a photo it cannot read, like HEIC, turned into PNG.
 */
export async function openDocument(uri: string, picture: boolean): Promise<{ path: string; name: string }> {
  return invoke<{ path: string; name: string }>("open_document", { uri, picture });
}

/** On a phone, removes a staged file once the core is done with it. */
export async function discardDocument(path: string): Promise<void> {
  return invoke<void>("discard_document", { path });
}

/** On a phone, removes the document at `uri` the player picked to save to while it is still empty. */
export async function removeUnsavedDocument(uri: string): Promise<void> {
  return invoke<void>("remove_unsaved_document", { uri });
}

/** On a phone, reads play from the usage history since the last read. */
export async function readUsage(): Promise<UsageRead> {
  return invoke<UsageRead>("read_usage");
}

/**
 * On a phone, takes away the line about play whose times a read guessed while
 * it still names `shown`, the play the page showed it for, and gives what it
 * names after, so play a read named meanwhile keeps its line.
 */
export async function hideClockGuess(shown: ClockGuess): Promise<ClockGuess | null> {
  return invoke<ClockGuess | null>("hide_clock_guess", { shown });
}

/** On a phone, the apps to pick games from, games first. */
export async function listPhoneApps(): Promise<PhoneApp[]> {
  return invoke<PhoneApp[]>("list_phone_apps");
}

/** On a phone, adds the picked apps as games, each with its icon as cover. */
export async function addPhoneGames(apps: Pick<PhoneApp, "package" | "label">[]): Promise<Game[]> {
  return invoke<Game[]>("add_phone_games", { apps });
}

export async function listGames(): Promise<Game[]> {
  return invoke<Game[]>("list_games");
}

export async function createGame(input: CreateGameInput): Promise<Game> {
  return invoke<Game>("create_game", { input });
}

export async function updateGame(
  id: string,
  input: UpdateGameInput,
): Promise<Game> {
  return invoke<Game>("update_game", { id, input });
}

export async function deleteGame(id: string): Promise<boolean> {
  return invoke<boolean>("delete_game", { id });
}

export async function listGameAssets(gameId: string): Promise<GameAssetView[]> {
  return invoke<GameAssetView[]>("list_game_assets", { gameId });
}

export async function listPreferredGameAssets(): Promise<GameAssetView[]> {
  return invoke<GameAssetView[]>("list_preferred_game_assets");
}

/** The covers of some games as data URLs, for a picture the page draws and saves. */
export async function getCoverDataUrls(gameIds: string[]): Promise<Record<string, string>> {
  return invoke<Record<string, string>>("get_cover_data_urls", { gameIds });
}

export async function scanGameAssets(gameId: string): Promise<GameAssetView[]> {
  return invoke<GameAssetView[]>("scan_game_assets", { gameId });
}

export async function openArtworkFile(sourcePath: string): Promise<ArtworkSource> {
  return invoke<ArtworkSource>("open_artwork_file", { sourcePath });
}

export async function openGameAssetSource(gameId: string, assetId: string): Promise<ArtworkSource> {
  return invoke<ArtworkSource>("open_game_asset_source", { gameId, assetId });
}

export async function importGameAsset(
  gameId: string,
  sourcePath: string,
  crop: CropRect,
): Promise<GameAssetView[]> {
  return invoke<GameAssetView[]>("import_game_asset", {
    gameId,
    sourcePath,
    crop,
  });
}

/** Deletes one of a game's images, never the file it came from. */
export async function deleteGameAsset(gameId: string, assetId: string): Promise<GameAssetView[]> {
  return invoke<GameAssetView[]>("delete_game_asset", { gameId, assetId });
}

export async function cropGameAsset(gameId: string, assetId: string, crop: CropRect): Promise<GameAssetView[]> {
  return invoke<GameAssetView[]>("crop_game_asset", { gameId, assetId, crop });
}

export async function setPreferredGameAsset(
  gameId: string,
  assetId: string,
): Promise<boolean> {
  return invoke<boolean>("set_preferred_game_asset", {
    gameId,
    assetId,
  });
}

/**
 * Every session and each game's totals. Trust labels of the last `recentDays` days count as recent.
 * Unless `checked`, the core takes only the chain checks it remembers, which is quick.
 */
export async function listSessions(recentDays: number, checked: boolean): Promise<SessionList> {
  return invoke<SessionList>("list_sessions", { recentDays, checked });
}

/**
 * Each game's time per bucket from the local day `from` up to but not
 * including `to`, both as `toDayKey` gives them. Running sessions count up
 * to the tracker's latest tick.
 */
export async function getPlayTotals(
  from: string,
  to: string,
  bucket: PlayBucket,
  gameId?: string,
): Promise<PlayTotal[]> {
  return invoke<PlayTotal[]>("get_play_totals", { from, to, bucket, gameId: gameId ?? null });
}

/** The journal's week from the local Monday `from`, "2026-10-05", worked out by the core. */
export async function getJournalWeek(from: string): Promise<JournalWeekPlay> {
  return invoke<JournalWeekPlay>("get_journal_week", { from });
}

/** A year of play for the stats page. */
export async function getYearPlay(year: number): Promise<YearPlay> {
  return invoke<YearPlay>("get_year_play", { year });
}

/** A month of play, January as 1, for the stats page and the recap of the journal. */
export async function getMonthPlay(year: number, month: number): Promise<MonthPlay> {
  return invoke<MonthPlay>("get_month_play", { year, month });
}

/** Every day with play up to today, for the stats page's all time view. */
export async function getAllTimePlay(): Promise<YearPlay> {
  return invoke<YearPlay>("get_all_time_play");
}

/** Each launcher's part of all the time played up to today, with each game's part of it. */
export async function getLauncherPlay(): Promise<LauncherPlay[]> {
  return invoke<LauncherPlay[]>("get_launcher_play");
}

/** The last `days` local days of play, today included. */
export async function getRecentPlay(days: number): Promise<RecentPlay> {
  return invoke<RecentPlay>("get_recent_play", { days });
}

/** Where the first play lies, of all or of the game `gameId` as shown, so a page reaches back to its year. */
export async function getFirstPlay(gameId?: string): Promise<string | null> {
  return invoke<string | null>("get_first_play", { gameId: gameId ?? null });
}

/** Why a game's page should suggest stepping aside, or null. */
export async function getStepsAsideHint(gameId: string): Promise<StepsAsideHint | null> {
  return invoke<StepsAsideHint | null>("get_steps_aside_hint", { gameId });
}

/** This PC's running sessions as of the tracker's latest tick, and today's play. */
export async function getActiveSessions(): Promise<ActiveSessions> {
  return invoke<ActiveSessions>("get_active_sessions");
}

/** The revision of the library, which moves with every change the pages load. */
export async function getLibraryRevision(): Promise<number> {
  return invoke<number>("get_library_revision");
}

/** The events of a game's sessions without the checkpoints, newest first. */
export async function getNotableEventsForGame(gameId: string): Promise<NotableEvent[]> {
  return invoke<NotableEvent[]>("get_notable_events_for_game", { gameId });
}

/** The events of the sessions `sessionIds` without the checkpoints, newest first. */
export async function getNotableEventsForSessions(sessionIds: string[]): Promise<NotableEvent[]> {
  return invoke<NotableEvent[]>("get_notable_events_for_sessions", { sessionIds });
}

/** What brings Vaultime's updates when a distribution package installed it, like "the AUR". */
export async function updatesManagedBy(): Promise<string | null> {
  return invoke<string | null>("updates_managed_by");
}

/** The version the website offers when it is newer, for a build whose updates come from there. */
export async function newerRelease(): Promise<string | null> {
  return invoke<string | null>("newer_release");
}

/**
 * Downloads the newest version, installs it and starts it, quitting first as every quit does, and tells `onStep`
 * how it goes. Answers the version it installs, or null when none is newer. On Windows the installer ends
 * Vaultime, so no answer comes.
 */
export async function installUpdate(onStep: (step: UpdateStep) => void): Promise<string | null> {
  return invoke<string | null>("install_update", { onStep: new Channel<UpdateStep>(onStep) });
}

/** Opens the folder of the app's logs in the file manager, on a desktop. */
export async function openLogFolder(): Promise<void> {
  return invoke<void>("open_log_folder");
}

/** Saves the app's logs into one `.txt` file at `path`, for a phone, whose log folder no file manager opens. */
export async function saveLogs(path: string): Promise<void> {
  return invoke<void>("save_logs", { path });
}

/** The Steam screenshots taken during these sessions, for the ones this PC recorded. */
export async function getSessionScreenshots(sessionIds: string[]): Promise<SessionScreenshots[]> {
  return invoke<SessionScreenshots[]>("session_screenshots", { sessionIds });
}

/** One Steam screenshot in full, as a data URL. */
export async function getSteamScreenshot(appId: string, file: string): Promise<string> {
  return invoke<string>("steam_screenshot", { appId, file });
}

/** Saves every finished session to `path` and returns how many. */
export async function exportSessions(path: string, format: ExportFormat): Promise<number> {
  return invoke<number>("export_sessions", { path, format });
}

/** Saves the year card, a PNG image as base64, to a `.png` file. */
export async function saveShareImage(path: string, pngBase64: string): Promise<void> {
  return invoke<void>("save_share_image", { path, pngBase64 });
}

/** Counts a closed session only up to `endedAt`, with a reason. */
export async function trimSession(
  sessionId: string,
  endedAt: string,
  reason: string,
  offsetMs: number | null = null,
): Promise<Session> {
  return invoke<Session>("trim_session", { sessionId, endedAt, offsetMs, reason });
}

/** Programs the player said are no game, newest first. */
export async function listIgnoredPrograms(): Promise<IgnoredProgram[]> {
  return invoke<IgnoredProgram[]>("list_ignored_programs");
}

/** Never offers this program again and never counts it. */
export async function ignoreProgram(path: string, title: string): Promise<void> {
  await invoke<void>("ignore_program", { path, title });
}

/** Lets discovery offer an ignored program again and the tracker count it. */
export async function allowProgram(pathKey: string): Promise<boolean> {
  return invoke<boolean>("allow_program", { pathKey });
}

/** Makes a game count only while no other game runs, like a launcher, or always again. */
export async function setGameStepsAside(gameId: string, stepsAside: boolean): Promise<Game> {
  return invoke<Game>("set_game_steps_aside", { gameId, stepsAside });
}

/** Whether the game programs in a game's install folder count for it. */
export async function getFolderMatch(gameId: string): Promise<FolderMatch> {
  return invoke<FolderMatch>("get_folder_match", { gameId });
}

/** Makes a game one of the player's favorites, or no longer. */
export async function setGameFavorite(gameId: string, favorite: boolean): Promise<Game> {
  return invoke<Game>("set_game_favorite", { gameId, favorite });
}

/** What a closed session would keep when it counted only up to `endedAt`. */
export async function previewTrim(sessionId: string, endedAt: string, offsetMs: number | null = null): Promise<TrimPreview> {
  return invoke<TrimPreview>("preview_trim", { sessionId, endedAt, offsetMs });
}

/** Takes all time out of a closed session, with a reason. */
export async function discardSession(sessionId: string, reason: string): Promise<Session> {
  return invoke<Session>("discard_session", { sessionId, reason });
}

/** Adds play Vaultime did not see, labeled Manual. */
export async function addManualSession(
  gameId: string,
  startedAt: string,
  runtimeMs: number,
  reason: string,
  launcher: string | null,
): Promise<Session> {
  return invoke<Session>("add_manual_session", { gameId, startedAt, runtimeMs, reason, launcher });
}

/** Every status change of every game, oldest first. */
export async function listStatusChanges(): Promise<GameStatusChange[]> {
  return invoke<GameStatusChange[]>("list_status_changes");
}

export async function setGameStatus(gameId: string, status: GameStatus | "none"): Promise<GameStatusChange | null> {
  return invoke<GameStatusChange | null>("set_game_status", { gameId, status });
}

export async function listSessionNotes(): Promise<SessionNote[]> {
  return invoke<SessionNote[]>("list_session_notes");
}

/** An empty note removes it. */
export async function setSessionNote(sessionId: string, note: string): Promise<SessionNote | null> {
  return invoke<SessionNote | null>("set_session_note", { sessionId, note });
}

export async function listEarlierPlaytime(): Promise<EarlierPlaytime[]> {
  return invoke<EarlierPlaytime[]>("list_earlier_playtime");
}

/** What an import from Steam would add, without storing anything. */
export async function previewSteamPlaytime(): Promise<SteamPlaytimePreview> {
  return invoke<SteamPlaytimePreview>("preview_steam_playtime");
}

export async function importSteamPlaytime(): Promise<SteamPlaytimePreview> {
  return invoke<SteamPlaytimePreview>("import_steam_playtime");
}

/** Removes all playtime imported from Steam. Returns how many games had some. */
export async function removeSteamPlaytime(): Promise<number> {
  return invoke<number>("remove_steam_playtime");
}

export async function getAutoBackupFolder(): Promise<string> {
  return invoke<string>("get_auto_backup_folder");
}

export async function listBackupSnapshots(): Promise<BackupSnapshot[]> {
  return invoke<BackupSnapshot[]>("list_backup_snapshots");
}

export async function exportLocalBackup(
  destinationDir: string,
): Promise<LocalBackupSummary> {
  return invoke<LocalBackupSummary>("export_local_backup", { destinationDir });
}

/** Saves a backup of everything as one file at `destination`. */
export async function exportBackupFile(destination: string): Promise<LocalBackupSummary> {
  return invoke<LocalBackupSummary>("export_backup_file", { destination });
}

/** Lists a saved backup file in the history once it reached its place, under the name it got there. */
export async function recordSavedBackup(checksum: string, name: string): Promise<void> {
  return invoke<void>("record_saved_backup", { checksum, name });
}

/** What the backup folder or backup file at `path` holds. */
export async function inspectLocalBackup(
  path: string,
): Promise<LocalBackupSummary> {
  return invoke<LocalBackupSummary>("inspect_local_backup", { path });
}

/** Restores a backup. With `takeOver`, a fresh install continues as the PC that made it. */
export async function importLocalBackup(
  path: string,
  takeOver: boolean,
): Promise<LocalBackupSummary> {
  return invoke<LocalBackupSummary>("import_local_backup", { path, takeOver });
}

/** Programs from the game folders that ran in front for a while, the last seen first. */
export async function listSeenGames(): Promise<SeenGame[]> {
  return invoke<SeenGame[]>("list_seen_games");
}

/** The timer running for play away from this PC, if any. */
export async function getAwayTimer(): Promise<AwayTimer | null> {
  return invoke<AwayTimer | null>("get_away_timer");
}

/** Saves the timed play as a Manual session and stops the timer, both or neither. */
export async function saveAwayPlay(
  gameId: string,
  startedAt: string,
  runtimeMs: number,
  reason: string,
  launcher: string | null,
): Promise<Session> {
  return invoke<Session>("save_away_play", { gameId, startedAt, runtimeMs, reason, launcher });
}

/** Starts timing play of a game away from this PC. */
export async function startAwayTimer(gameId: string): Promise<AwayTimer> {
  return invoke<AwayTimer>("start_away_timer", { gameId });
}

/** Stops the timer, once its play was saved or set aside. */
export async function clearAwayTimer(): Promise<void> {
  await invoke("clear_away_timer");
}

/** Where backups sync, if anywhere. */
export async function getSyncFolder(): Promise<string | null> {
  return invoke<string | null>("get_sync_folder");
}

/**
 * Keeps backups in sync in `path`, or stops with null, which forgets the folder's key on this PC. A folder
 * with no key file and no backups is encrypted, with its recovery key to show once.
 */
export async function setSyncFolder(path: string | null): Promise<ChosenFolder> {
  return invoke<ChosenFolder>("set_sync_folder", { path });
}

/** How the sync folder is encrypted, as this PC sees it, read without asking the player. */
export async function syncFolderKeyState(): Promise<FolderKeyState | null> {
  return invoke<FolderKeyState | null>("sync_folder_key_state");
}

/** What a step on the sync folder that still runs waits for, as one started before the section was shown again, null while none runs. */
export async function syncFolderStepRuns(): Promise<FolderStep | null> {
  return invoke<FolderStep | null>("sync_folder_step_runs");
}

/** Reads the sync folder's key as the player asked, which may have the system ask to unlock its keyring. */
export async function unlockSyncFolderKey(): Promise<void> {
  return invoke<void>("unlock_sync_folder_key");
}

/** Lets go of the key of an earlier pick of the sync folder that stopped halfway, so a new folder can be chosen. */
export async function letGoOfSyncFolderPick(): Promise<void> {
  return invoke<void>("let_go_of_sync_folder_pick");
}

/** Opens the sync folder another PC encrypted with its recovery key, and copies a backup of this PC there. */
export async function openSyncFolderWithRecoveryKey(recoveryKey: string): Promise<void> {
  return invoke<void>("open_sync_folder_with_recovery_key", { recoveryKey });
}

/** Encrypts a sync folder of plain backups and returns its recovery key, shown once. */
export async function encryptSyncFolder(): Promise<NewRecoveryKey> {
  return invoke<NewRecoveryKey>("encrypt_sync_folder");
}

/** Deletes the plain backups of another PC from the encrypted sync folder. */
export async function deleteSyncFolderPlainBackups(deviceId: string): Promise<void> {
  return invoke<void>("delete_sync_folder_plain_backups", { deviceId });
}

/**
 * Changes the key of the sync folder and returns the new recovery key, shown
 * once. With `account` the cloud account's other devices take it by themselves.
 */
export async function changeSyncFolderKey(account: boolean): Promise<NewRecoveryKey> {
  return invoke<NewRecoveryKey>("change_sync_folder_key", { account });
}

/** Notes that the player keeps the recovery key of the sync folder's key whose check is `check`. */
export async function confirmSyncFolderRecoveryKey(check: string): Promise<void> {
  return invoke<void>("confirm_sync_folder_recovery_key", { check });
}

/**
 * Takes the sync folder's key from the cloud account this PC is signed in to.
 * Whether it opened the folder. Unless the player `asked`, the keyring never
 * asks, and one that would fails as locked.
 */
export async function openSyncFolderWithAccount(asked: boolean): Promise<boolean> {
  return invoke<boolean>("open_sync_folder_with_account", { asked });
}

/** Shows a new code that lets one PC into the sync folder. */
export async function offerSyncFolderCode(): Promise<JoinOffer> {
  return invoke<JoinOffer>("offer_sync_folder_code");
}

/** What came of the code this PC shows, null once none shows. */
export async function lookAtSyncFolderCode(): Promise<JoinOffer | null> {
  return invoke<JoinOffer | null>("look_at_sync_folder_code");
}

/** Lets in the PC that typed the code this PC shows. */
export async function letInSyncFolderPc(): Promise<JoinOffer> {
  return invoke<JoinOffer>("let_in_sync_folder_pc");
}

/** Ends the code this PC shows. */
export async function endSyncFolderCode(): Promise<void> {
  return invoke<void>("end_sync_folder_code");
}

/** Takes a code another PC shows, on a PC without the folder's key. */
export async function takeSyncFolderCode(code: string): Promise<JoinStep> {
  return invoke<JoinStep>("take_sync_folder_code", { code });
}

/** Looks for the answer to the code this PC took. Once the key came, a backup of this PC goes into the folder. */
export async function waitForSyncFolderKey(): Promise<JoinStep> {
  return invoke<JoinStep>("wait_for_sync_folder_key");
}

/** Stops waiting for the answer to a code. */
export async function stopWaitingForSyncFolderKey(): Promise<void> {
  return invoke<void>("stop_waiting_for_sync_folder_key");
}

/** Saves the recovery key of the sync folder to a text file, and returns where it went. */
export async function syncFolderSaveRecoveryKey(path: string, recoveryKey: string): Promise<string> {
  return invoke<string>("save_sync_folder_recovery_key", { path, recoveryKey });
}

/** The newest backup of every PC in the sync folder, this one's too. */
export async function listSyncFolderPcs(): Promise<FolderPc[]> {
  return invoke<FolderPc[]>("list_sync_folder_pcs");
}

/** What merging a PC's newest sync folder backup would bring in. It stays put together until merged or let go. */
export async function previewSyncMerge(deviceId: string, trustNewKeys = false): Promise<MergePreview> {
  return invoke<MergePreview>("preview_sync_merge", { deviceId, trustNewKeys });
}

export async function mergeSyncBackup(
  deviceId: string,
  choices: GameChoice[],
  trustNewKeys = false,
): Promise<MergeSummary> {
  return invoke<MergeSummary>("merge_sync_backup", { deviceId, choices, trustNewKeys });
}

export async function discardSyncMerge(deviceId: string): Promise<void> {
  return invoke<void>("discard_sync_merge", { deviceId });
}

/** Merges the newer sync folder backups of PCs merged here before, as far as they need no choice of the player. */
export async function mergeDueSyncBackups(): Promise<AutoMerge[]> {
  return invoke<AutoMerge[]>("merge_due_sync_backups");
}

/** A PC's newest sync folder backup as a restore would see it. */
export async function inspectSyncBackup(deviceId: string): Promise<LocalBackupSummary> {
  return invoke<LocalBackupSummary>("inspect_sync_backup", { deviceId });
}

/** Restores the sync folder backup the inspection showed. With `takeOver`, a fresh install continues as its PC. */
export async function restoreSyncBackup(deviceId: string, takeOver: boolean): Promise<LocalBackupSummary> {
  return invoke<LocalBackupSummary>("restore_sync_backup", { deviceId, takeOver });
}

export async function listSettings(): Promise<Setting[]> {
  return invoke<Setting[]>("list_settings");
}

export async function setSetting(
  key: string,
  value: string,
): Promise<boolean> {
  return invoke<boolean>("set_setting", { key, value });
}

export async function getTrackingDiagnostics(): Promise<TrackingDiagnostics> {
  return invoke<TrackingDiagnostics>("get_tracking_diagnostics");
}

/** The window size picked on this PC and which presets fit its screen. */
export async function getWindowSize(): Promise<WindowSizeState> {
  return invoke<WindowSizeState>("get_window_size");
}

/** Saves a window size for this PC, the window takes it right away. */
export async function setWindowSize(choice: WindowSizeChoice): Promise<WindowSizeState> {
  return invoke<WindowSizeState>("set_window_size", { choice });
}

/** The show of the window that waits for the page to paint, none when the window waits for nothing. */
export async function windowShowWaiting(): Promise<WindowWait | null> {
  return invoke<WindowWait | null>("window_show_waiting");
}

/** Tells the core the page painted for a show of the window, which then shows. */
export async function windowPainted(show: number): Promise<void> {
  await invoke("window_painted", { show });
}

/** Whether this system shows a tray icon, so closing the window can keep tracking. */
export async function trayStatus(): Promise<TrayStatus> {
  return invoke<TrayStatus>("tray_status");
}

/** Whether Vaultime starts when the player logs in, as the system's own settings have it. */
export async function loginItem(): Promise<LoginItem> {
  return invoke<LoginItem>("login_item");
}

/** Opens System Settings of a Mac at the login items, where only the player lets Vaultime start again. */
export async function openLoginItems(): Promise<void> {
  await invoke("open_login_items");
}

/** Opens System Settings of a Mac at Files and Folders, where the player allows Vaultime a folder macOS asks about. */
export async function openPrivacySettings(): Promise<void> {
  await invoke("open_privacy_settings");
}

export async function discoverGames(
  paths: string[],
): Promise<DiscoveredGame[]> {
  return invoke<DiscoveredGame[]>("discover_games", { paths });
}

/** Games from every launcher other than Steam that are installed on this PC. */
export async function discoverLauncherGames(): Promise<DiscoveredGame[]> {
  return invoke<DiscoveredGame[]>("discover_launcher_games");
}

export async function discoverSteamGames(): Promise<DiscoveredGame[]> {
  return invoke<DiscoveredGame[]>("discover_steam_games");
}

export async function getDefaultScanPaths(): Promise<string[]> {
  return invoke<string[]>("get_default_scan_paths");
}

/** The games looks offer that are still new, and the games looks added that wait for an answer. */
export async function listFoundGames(): Promise<NewGames> {
  return invoke<NewGames>("list_found_games");
}

/** Stops asking about these added games, as the player answered. */
export async function keepAddedGames(gameIds: string[]): Promise<void> {
  return invoke<void>("keep_added_games", { gameIds });
}

/** Makes an added game count as the game it seemed to be another install of, or as the game that one counts as by now. */
export async function linkAddedGame(gameId: string, sameGameId: string): Promise<void> {
  return invoke<void>("link_added_game", { gameId, sameGameId });
}

/** Remembers that a list showed these games, which the look for new games offers no more and adds only once one runs. The core works out what marks each, and leaves out games in the library. */
export async function rememberOfferedGames(games: DiscoveredGame[]): Promise<number> {
  return invoke<number>("remember_offered_games", { games });
}

export async function importDiscoveredGames(
  discoveries: DiscoveredGame[],
): Promise<Game[]> {
  return invoke<Game[]>("import_discovered_games", { discoveries });
}

/** The background picture as a data URL, null without one. */
export async function getBackgroundImage(): Promise<string | null> {
  return invoke<string | null>("get_background_image");
}

/** Stores a scaled down copy of a picture as the background and returns it. */
export async function setBackgroundImage(sourcePath: string): Promise<string> {
  return invoke<string>("set_background_image", { sourcePath });
}

/** Uses a game's artwork as the background and returns it. */
export async function setBackgroundFromGame(gameId: string): Promise<string> {
  return invoke<string>("set_background_from_game", { gameId });
}

export async function clearBackgroundImage(): Promise<boolean> {
  return invoke<boolean>("clear_background_image");
}

/**
 * Colors the tray icon and the title bar like the page, and the next start
 * like Home. False when nothing changed.
 */
export async function setWindowLook(look: WindowLook, home: WindowLook): Promise<boolean> {
  return invoke<boolean>("set_window_look", { look, home });
}
