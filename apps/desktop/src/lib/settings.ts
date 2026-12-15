// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Every setting the pages read or change, with how its stored text reads.
// A missing or unknown value reads as the default, so a setting written by
// a newer Vaultime or by hand never breaks a page.

import {
  BACKGROUND_BLUR_PX,
  BACKGROUND_DIM_PERCENT,
  BACKGROUND_SOURCES,
  DEFAULT_IDLE_THRESHOLD_SECS,
  MIN_IDLE_THRESHOLD_SECS,
  TEXT_SIZE_CHOICES_PERCENT,
} from "@/lib/constants";
import { GAME_GROUPS, type GameGroup } from "@/lib/game-groups";
import { GAME_SORTS, type GameSort } from "@/lib/game-sort";
import { DEFAULT_APPEARANCE, GROUND_IDS, isAccent, MODE_CHOICES, type Appearance } from "@/lib/theme";

/** One stored setting: its key in the settings table and how its text reads and is written. */
export interface SettingSpec<T> {
  readonly key: string;
  read: (stored: string | undefined) => T;
  write: (value: T) => string;
}

function spec<T>(key: string, read: (stored: string | undefined) => T, write: (value: T) => string): SettingSpec<T> {
  return { key, read, write };
}

/** What the core reads as on for a switch that is off unless set, see `TrackingSettings::load`. */
const ON_WORDS = ["1", "true", "yes", "on"];

/** On or off, as the core reads it: on by default unless `false`, or off unless one of `ON_WORDS`. */
function flag(key: string, fallback: boolean): SettingSpec<boolean> {
  return spec(key, (stored) => (fallback ? stored !== "false" : ON_WORDS.includes(stored ?? "")), String);
}

/** One word of `choices`. */
function choice<T extends string>(key: string, choices: readonly T[], fallback: T): SettingSpec<T> {
  return spec(key, (stored) => (choices.includes(stored as T) ? (stored as T) : fallback), (value) => value);
}

/** Any text, null when empty. */
function text(key: string): SettingSpec<string | null> {
  return spec(key, (stored) => stored || null, (value) => value ?? "");
}

/** A whole number within `range`, rounded and held in it. */
function clamped(key: string, range: { min: number; max: number; default: number }): SettingSpec<number> {
  return spec(
    key,
    (stored) => {
      const number = Number(stored);
      if (stored === undefined || stored === "" || !Number.isFinite(number)) return range.default;
      return Math.min(range.max, Math.max(range.min, Math.round(number)));
    },
    String,
  );
}

/** As the tracker reads it: whole seconds, at least the lowest threshold. */
function idleSeconds(key: string): SettingSpec<number> {
  return spec(
    key,
    (stored) => (stored && /^\+?\d+$/.test(stored) ? Math.max(Number(stored), MIN_IDLE_THRESHOLD_SECS) : DEFAULT_IDLE_THRESHOLD_SECS),
    String,
  );
}

/** One number of `choices`. */
function numberChoice<T extends number>(key: string, choices: readonly T[], fallback: T): SettingSpec<T> {
  return spec(key, (stored) => choices.find((option) => stored === String(option)) ?? fallback, String);
}

/** Yes or no once decided, null before. */
function decision(key: string): SettingSpec<boolean | null> {
  return spec(
    key,
    (stored) => (stored === "true" ? true : stored === "false" ? false : null),
    (value) => (value === null ? "" : String(value)),
  );
}

/**
 * The settings the page may change, one per line. The keys are the same as
 * the settings with `page` in db/roles.rs, which a test there checks.
 */
export const SETTINGS = {
  /** Seconds without input before play counts as idle. */
  idleThreshold: idleSeconds("idle_threshold_seconds"),
  /** A game in the background counts as played. */
  backgroundActive: flag("treat_background_as_active", false),
  /** Closing the window keeps Vaultime in the tray. */
  closeToTray: flag("close_to_tray", true),
  /** Automatic local backups. */
  autoBackup: flag("auto_backup_enabled", true),
  /** Where automatic backups go, null for the default folder. */
  autoBackupFolder: text("auto_backup_folder"),
  /** Automatic cloud backups while signed in. */
  cloudAutoBackup: flag("cloud_auto_backup_enabled", true),
  /** Cloud backup on this PC, which shows the Cloud page. Null on PCs from before the switch, until the first start decides. */
  cloudBackup: decision("cloud_backup"),
  /** The address of the cloud server this PC connected to last. */
  cloudServer: text("cloud_server"),
  /** How All games sorts the games, under its name from when the rail listed them. */
  librarySort: choice("rail_sort", Object.keys(GAME_SORTS) as GameSort[], "recent"),
  /** How All games groups the games. */
  libraryGroup: choice("library_group", Object.keys(GAME_GROUPS) as GameGroup[], "none"),
  /** Looking for new games in the launchers, at start and when an unknown game runs. */
  autoDiscover: flag("auto_discover_on_start", true),
  /** Steam screenshots in the journal. */
  journalScreenshots: flag("journal_steam_screenshots", true),
  /** Dark, light or the system's mode. */
  appearanceMode: choice("appearance_mode", MODE_CHOICES, DEFAULT_APPEARANCE.mode),
  /** The ground tone. */
  appearanceGround: choice("appearance_ground", GROUND_IDS, DEFAULT_APPEARANCE.ground),
  /** The accent color, stored in lower case. */
  appearanceAccent: spec("appearance_accent", (stored) => (isAccent(stored) ? stored.toLowerCase() : DEFAULT_APPEARANCE.accent), String),
  /** How far the background picture is dimmed. */
  backgroundDim: clamped("background_dim", BACKGROUND_DIM_PERCENT),
  /** How far the background picture is blurred. */
  backgroundBlur: clamped("background_blur", BACKGROUND_BLUR_PX),
  /** Where the background comes from. */
  backgroundSource: choice("background_source", BACKGROUND_SOURCES, DEFAULT_APPEARANCE.source),
  /** The game that lights the pages not about one, null for the one playing or played last. */
  appearanceGame: text("appearance_game"),
  /** The text size on a desktop, in percent. */
  textSize: numberChoice("text_size", TEXT_SIZE_CHOICES_PERCENT, DEFAULT_APPEARANCE.textSize),
  /** The version whose changes the player saw or set aside. */
  whatsNewSeen: text("whats_new_seen"),
  /** The player hid the line on a phone that Android may pause Vaultime. */
  pauseNoticeHidden: flag("pause_notice_hidden", false),
  /** The month whose recap the player put away at the top of the journal, "2026-11", on this device. */
  monthRecapPutAway: text("month_recap_put_away"),
} as const;

type StoredValues = Record<string, string | undefined>;

export type SaveSetting = <T>(setting: SettingSpec<T>, value: T) => Promise<void>;

/** The value of `setting` in the stored `values`. */
export function readSetting<T>(values: StoredValues, setting: SettingSpec<T>): T {
  return setting.read(values[setting.key]);
}

/** The setting that stores each part of the look. */
const APPEARANCE_SETTINGS: { [Part in keyof Appearance]: SettingSpec<Appearance[Part]> } = {
  mode: SETTINGS.appearanceMode,
  ground: SETTINGS.appearanceGround,
  accent: SETTINGS.appearanceAccent,
  source: SETTINGS.backgroundSource,
  dim: SETTINGS.backgroundDim,
  blur: SETTINGS.backgroundBlur,
  game: SETTINGS.appearanceGame,
  textSize: SETTINGS.textSize,
};

/** The look from stored settings. */
export function appearanceFromSettings(values: StoredValues): Appearance {
  const part = <Part extends keyof Appearance>(name: Part) => readSetting(values, APPEARANCE_SETTINGS[name]);
  return {
    mode: part("mode"),
    ground: part("ground"),
    accent: part("accent"),
    source: part("source"),
    dim: part("dim"),
    blur: part("blur"),
    game: part("game"),
    textSize: part("textSize"),
  };
}

/** For each part of `appearance`, the key of its setting and a call that saves it. */
export function appearanceSaves(
  appearance: Partial<Appearance>,
): { key: string; save: (saveSetting: SaveSetting) => Promise<void> }[] {
  const one = <Part extends keyof Appearance>(name: Part) => {
    const setting = APPEARANCE_SETTINGS[name];
    const value = appearance[name] as Appearance[Part];
    return { key: setting.key, save: (saveSetting: SaveSetting) => saveSetting(setting, value) };
  };
  return (Object.keys(appearance) as (keyof Appearance)[]).map((name) => one(name));
}
