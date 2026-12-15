// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * A page of each route with the sample data, and a text only that page
 * shows, never the rail or the tabs, so finding it means the page drew. The
 * page tests open each one and fail for a route left out, and the layout
 * checks measure each one. With `android=1`, as App.test.tsx and the Android
 * pass open them, game-6 is a game picked among a phone's apps.
 */
export const SAMPLE_PAGES: [string, string][] = [
  ["/home", "Active share"],
  ["/library", "Last played"],
  ["/library/game-2", "Sessions"],
  ["/library/game-6", "Sessions"],
  ["/library/stand-in", "sessions of (PC|Device) not in the backup"],
  ["/journal", "This week"],
  ["/stats", "Longest streak"],
  ["/stats/year", "^Your \\d{4}$"],
  ["/settings", "Appearance"],
  ["/cloud", "Your server"],
];

/**
 * Pages that stand on a day of their own, which the preview's `?clock=`
 * sets, and a text only that page shows. The layout checks measure them with
 * the sample pages. The page tests read the sample data at one clock, so the
 * tests of each page cover them there.
 */
export const CLOCKED_PAGES: [string, string][] = [
  // November tells of the sample data's game new in it.
  ["/stats?month=2026-11&clock=2026-12-03T20-30", "New in your journal"],
  // The recap of November on the third day of December.
  ["/journal?clock=2026-12-03T20-30", "^Your November$"],
];

/** Every page the layout checks measure. */
export const MEASURED_PAGES = [...SAMPLE_PAGES, ...CLOCKED_PAGES];

/** The pages a fresh install shows something of its own on, before anything was played, and a text of it. */
export const FIRST_PLAY_PAGES: [string, string][] = [
  ["/journal", "Your first session starts the journal"],
  ["/stats", "Your year fills in as you play"],
];
