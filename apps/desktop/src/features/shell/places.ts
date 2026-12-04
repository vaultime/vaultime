// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import {
  BookOpen,
  CalendarRange,
  ChartNoAxesColumn,
  Cloud,
  Heart,
  House,
  Layers,
  Settings2,
  type LucideIcon,
} from "lucide-react";

/** Where the rail lists a place: with the pages at its top, in the library, or as an icon in its foot. */
export type RailPlace = "top" | "library" | "foot";

/** A page, or a view of one, that the rail and the command palette link to. */
export interface Place {
  /** Its id in the command palette. */
  id: string;
  label: string;
  /** A longer name where only its icon shows it. */
  title?: string;
  /** What the command palette says about it. */
  hint: string;
  to: string;
  icon: LucideIcon;
  rail?: RailPlace;
  /** Shown only while cloud backup is on. */
  cloud?: boolean;
  /** Offered only once this year has play, as a year without it has nothing to tell. */
  played?: boolean;
}

export const PLACES: Place[] = [
  { id: "page-home", label: "Home", hint: "What you play now and the last days", to: "/home", icon: House, rail: "top" },
  { id: "page-library", label: "All games", hint: "Every game in your library", to: "/library", icon: Layers, rail: "library" },
  {
    id: "page-favorites",
    label: "Favorites",
    hint: "The games you marked with a heart",
    to: "/library?favorites=1",
    icon: Heart,
    rail: "library",
  },
  { id: "page-journal", label: "Journal", hint: "Your play, week by week", to: "/journal", icon: BookOpen, rail: "top" },
  { id: "page-stats", label: "Stats", hint: "Your year in numbers", to: "/stats", icon: ChartNoAxesColumn, rail: "top" },
  {
    id: "page-year-in-games",
    label: "Year in games",
    hint: "Your year told in chapters",
    to: "/stats/year",
    icon: CalendarRange,
    played: true,
  },
  {
    id: "page-cloud",
    label: "Cloud",
    title: "Cloud backup",
    hint: "Encrypted backups on the server",
    to: "/cloud",
    icon: Cloud,
    rail: "foot",
    cloud: true,
  },
  { id: "page-settings", label: "Settings", hint: "Tracking, backups and more", to: "/settings", icon: Settings2, rail: "foot" },
];

/**
 * The places a phone switches between, in order, each named for what it
 * holds: the tabs of the compact shell, where Settings and Cloud open from
 * the app bar, the narrow rail of a medium window, with Settings and Cloud
 * at its foot, and the links of a phone's rail, which lead there as the
 * tabs do.
 */
export const TABS: { place: string; label: string }[] = [
  { place: "page-home", label: "Home" },
  { place: "page-journal", label: "Journal" },
  { place: "page-stats", label: "Stats" },
  { place: "page-library", label: "Library" },
];
