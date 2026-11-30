// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * What the pages ask of the system around them: file dialogs, links, the
 * log, events from the core, restarts, updates and the login item. Pages
 * take these from here and never from Tauri, which the lint checks, so the
 * demo and a phone can answer them their own way.
 */

export { listen } from "@tauri-apps/api/event";
export {
  disable as disableAutostart,
  enable as enableAutostart,
  isEnabled as autostartEnabled,
} from "@tauri-apps/plugin-autostart";
export { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
export { info, warn } from "@tauri-apps/plugin-log";
export { openUrl } from "@tauri-apps/plugin-opener";
export { relaunch } from "@tauri-apps/plugin-process";
export { check as checkForUpdate } from "@tauri-apps/plugin-updater";
