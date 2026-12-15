// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * What the pages ask of the system around them: file dialogs, links, the
 * log, events from the core, restarts, updates and the login item. Pages
 * take these from here and never from Tauri, which the lint checks, so the
 * demo and a phone can answer them their own way. A phone picks no folders
 * or programs (`CAN.useFiles`) but saves and opens single files through
 * Android's picker (`CAN.saveFiles`, `saveFile` and `openFile`).
 */

import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import type { OpenDialogOptions, SaveDialogOptions } from "@tauri-apps/plugin-dialog";
import { ARTWORK_DIALOG_EXTENSIONS, PHONE_ARTWORK_DIALOG_EXTENSIONS } from "./constants";
import { DEMO } from "./demo";
import { discardDocument, openDocument, removeUnsavedDocument, saveDocument, stageDocument } from "./tauri";

/** A build for a phone, as the Tauri CLI makes it for Android. */
export const PHONE = import.meta.env.TAURI_ENV_PLATFORM === "android";

/** A build for a Mac. */
export const MAC = import.meta.env.TAURI_ENV_PLATFORM === "darwin";

/**
 * A build whose web view draws the page in a hidden window, WebView2 on
 * Windows, so a show of the window waits for the page to paint. Same as
 * `PAINTS_WHILE_HIDDEN` in `window_paint.rs`.
 */
export const PAINTS_HIDDEN = !DEMO && import.meta.env.TAURI_ENV_PLATFORM === "windows";

/** How a shortcut with Ctrl, or Command on a Mac, and `key` reads: "Ctrl K", "⌘K" on a Mac. */
export function shortcutLabel(key: string): string {
  return MAC ? `⌘${key}` : `Ctrl ${key}`;
}

/**
 * What the pages call devices that keep playtime in general and the other
 * ones, which may be PCs beside a Mac too: a PC on a desktop, and a device on
 * Android, which may be a phone, a tablet or a Chromebook.
 */
export const ANY_DEVICE = PHONE ? "device" : "PC";

/** What the pages call the device they run on: a Mac on macOS, else as any other. */
export const DEVICE = MAC ? "Mac" : ANY_DEVICE;

/** What a build of the app can do. A page shows a control only when the build can do what it needs. */
export interface Capabilities {
  /** Pick and save files and folders with the system's dialogs. */
  useFiles: boolean;
  /** Save and open single files, through the system's dialogs or, on a phone, its file picker. */
  saveFiles: boolean;
  /** Open links, reach a cloud server and read what's new. */
  goOnline: boolean;
  /** Back up to a Vaultime server and keep the sign-in in the system's keystore. */
  cloudBackup: boolean;
  /** This PC's ledger, other PCs' backups and the sync folder. */
  meetOtherPcs: boolean;
  /** Pair with other devices over the network at home and sync with them. */
  pairDevices: boolean;
  /** Watch the programs of this PC: ignored programs and Steam's earlier playtime. */
  watchPrograms: boolean;
  /** Stay in the tray when the window closes and start with the system. */
  runInBackground: boolean;
  /** Give the window one of the fixed sizes. */
  sizeWindow: boolean;
  /** Update itself. */
  updateItself: boolean;
  /** Keep what the next start reads early, like the look, in the browser's storage. */
  keepLocalData: boolean;
  /** Color the window around the page with the look: the title bar and the tray icon, or a phone's bars. */
  colorWindow: boolean;
  /** Track games while they run, which the demo shows with its sample data. */
  trackLive: boolean;
  /** Make a picture of the year to share, which the demo shows without saving it. */
  shareImages: boolean;
  /** Read Steam's folders, like its screenshots, of which the demo has sample ones. */
  readSteam: boolean;
  /** Open the places with Ctrl and a digit or the comma, which a browser keeps for its tabs and settings. */
  openPlacesByKey: boolean;
}

/**
 * The desktop app does it all. The demo on the website stays in its page,
 * leaves nothing behind and leaves the browser the keys of its tabs. A phone
 * has no tray, window sizes or programs to watch, colors its bars where a
 * desktop colors its title bar, sees no game run, has no Steam, leaves
 * updates to the website, whose newest version Settings, About reads, and
 * saves and opens single files only through its file picker, never folders.
 */
export const CAN: Capabilities = {
  useFiles: !DEMO && !PHONE,
  saveFiles: !DEMO,
  goOnline: !DEMO,
  cloudBackup: !DEMO,
  meetOtherPcs: !DEMO,
  pairDevices: !DEMO,
  watchPrograms: !DEMO && !PHONE,
  runInBackground: !DEMO && !PHONE,
  sizeWindow: !DEMO && !PHONE,
  updateItself: !DEMO && !PHONE,
  keepLocalData: !DEMO,
  colorWindow: !DEMO,
  trackLive: !PHONE,
  shareImages: true,
  readSteam: !PHONE,
  openPlacesByKey: !DEMO,
};

export { onBackButtonPress } from "@tauri-apps/api/app";
export { listen } from "@tauri-apps/api/event";
export { disable as disableAutostart, enable as enableAutostart } from "@tauri-apps/plugin-autostart";
// The core reads the login item as the system's own settings have it.
export { loginItem, openLoginItems, openPrivacySettings } from "./tauri";
export { open as openFileDialog } from "@tauri-apps/plugin-dialog";

/** A name the save dialog offers, with its extension, like `vaultime-sessions.csv`. */
type SaveFileOptions = SaveDialogOptions & { defaultPath: string };

/**
 * Asks where to save a file and lets `write` write it, with a path the core
 * writes to. On a phone the core writes into the app's cache and Android
 * copies that into the document the player picked. Says where the file went
 * as a page names it: the path `write` returns or the one picked on a
 * desktop, the document's name on a phone, or null when the player
 * cancelled. Android makes the document as it is picked, so a save that
 * fails on a phone removes it again while it is empty, and Android one it
 * began to write, so no file named like a backup holds none.
 */
export async function saveFile(
  options: SaveFileOptions,
  write: (path: string) => Promise<string | void>,
): Promise<string | null> {
  const picked = await saveDialog(options);
  if (!picked) return null;
  if (!PHONE) return (await write(picked)) ?? picked;
  const failed = async (error: unknown): Promise<never> => {
    await removeUnsavedDocument(picked).catch(() => {});
    throw error;
  };
  const staged = await stageDocument(options.defaultPath).catch(failed);
  try {
    await write(staged);
  } catch (error) {
    await discardDocument(staged).catch(() => {});
    return failed(error);
  }
  return saveDocument(picked, staged).catch(failed);
}

/**
 * The backup files a picker offers to open: zips, under both spellings of
 * the extension on a desktop, as GTK matches them with their case, and on a
 * phone also under the older types Windows uploads them with to a cloud
 * drive and files whose provider names no type.
 */
export const BACKUP_FILES_TO_OPEN = [
  {
    name: "Vaultime backup",
    extensions: PHONE
      ? ["zip", "application/x-zip-compressed", "application/x-zip", "application/octet-stream"]
      : ["zip", "ZIP"],
  },
];

/** A file the player picked to read: a path the core opens, its name, and how to let it go once read. */
export interface OpenedFile {
  path: string;
  name: string;
  release: () => Promise<void>;
}

/** What the dialog that opens a file asks: its title and the types it offers. */
type OpenFileOptions = Omit<OpenDialogOptions, "multiple" | "directory">;

/**
 * Asks for one file to open. On a phone Android copies the document the
 * player picked into the app's cache, which `release` clears again.
 */
export async function openFile(options: OpenFileOptions): Promise<OpenedFile | null> {
  return openPicked(options, false);
}

/**
 * Asks for one picture to open, of the types the core reads, which the
 * dialog lists as `typeName`. A phone offers the photos of its camera too,
 * like HEIC, which Android turns into PNG for the core as it copies them,
 * and refuses a picture larger than the core reads.
 */
export async function openPicture({ title, typeName }: { title: string; typeName: string }): Promise<OpenedFile | null> {
  const extensions = PHONE ? PHONE_ARTWORK_DIALOG_EXTENSIONS : ARTWORK_DIALOG_EXTENSIONS;
  return openPicked({ title, filters: [{ name: typeName, extensions }] }, true);
}

async function openPicked(options: OpenFileOptions, picture: boolean): Promise<OpenedFile | null> {
  const picked = await openDialog({ ...options, multiple: false, directory: false });
  if (typeof picked !== "string") return null;
  if (!PHONE) return { path: picked, name: picked, release: async () => {} };
  const staged = await openDocument(picked, picture);
  return { ...staged, release: () => discardDocument(staged.path).catch(() => {}) };
}
export { info, warn } from "@tauri-apps/plugin-log";
export { openUrl } from "@tauri-apps/plugin-opener";
export { relaunch } from "@tauri-apps/plugin-process";
export { check as checkForUpdate } from "@tauri-apps/plugin-updater";
