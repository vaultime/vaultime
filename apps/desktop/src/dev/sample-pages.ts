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

/** The pages a fresh install shows something of its own on, before anything was played, and a text of it. */
export const FIRST_PLAY_PAGES: [string, string][] = [
  ["/journal", "Your first session starts the journal"],
  ["/stats", "Your year fills in as you play"],
];
