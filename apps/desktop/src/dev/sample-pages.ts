// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * A page of each route with the sample data, and a text it shows. The page
 * tests open each one and fail for a route left out, and the layout checks
 * measure each one. With `android=1`, as App.test.tsx and the Android pass
 * open them, game-6 is a game picked among a phone's apps.
 */
export const SAMPLE_PAGES: [string, string][] = [
  ["/home", "Active share"],
  ["/library", "All games"],
  ["/library/game-2", "Sessions"],
  ["/library/game-6", "Sessions"],
  ["/journal", "Journal"],
  ["/stats", "Longest streak"],
  ["/stats/year", "^Your \\d{4}$"],
  ["/settings", "Appearance"],
  ["/cloud", "Cloud"],
];
