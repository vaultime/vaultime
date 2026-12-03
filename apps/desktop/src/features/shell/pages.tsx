// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ReactNode } from "react";
import { CloudPage } from "@/features/cloud/CloudPage";
import { GameDetailsPage } from "@/features/game-details/GameDetailsPage";
import { JournalPage } from "@/features/journal/JournalPage";
import { HomePage } from "@/features/library/HomePage";
import { LibraryPage } from "@/features/library/LibraryPage";
import { SettingsPage } from "@/features/settings/SettingsPage";
import { StatsPage } from "@/features/stats/StatsPage";
import { YearInGamesPage } from "@/features/stats/YearInGamesPage";

// A new page takes its route here and its place, for the rail, the tabs and
// the palette, in places.ts, which leaves the pages out, so the parts of the
// shell load without them.

/** A route of the app below the shell. */
export interface PageRoute {
  path: string;
  element: ReactNode;
  /** Open only while cloud backup is on, else it leads to its setting. */
  cloud?: boolean;
}

export const ROUTES: PageRoute[] = [
  { path: "home", element: <HomePage /> },
  { path: "library", element: <LibraryPage /> },
  { path: "library/:gameId", element: <GameDetailsPage /> },
  { path: "journal", element: <JournalPage /> },
  { path: "stats", element: <StatsPage /> },
  { path: "stats/year/:year?", element: <YearInGamesPage /> },
  { path: "settings", element: <SettingsPage /> },
  { path: "cloud", element: <CloudPage />, cloud: true },
];
