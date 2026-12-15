// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The colors of the days of the year and month calendars, apart from them
// so a test works out the contrast of a day's number from these classes.

/** One fill per heat level, from no play to the most. The share card repeats the accent shares. */
export const HEAT_FILLS = ["bg-raised", "bg-accent/20", "bg-accent/35", "bg-accent/55", "bg-accent/75", "bg-accent"];

/** A day still to come or from before the history began, with its number. */
export const BLANK_DAY = "bg-raised/40 text-faint";

/**
 * The backing of the number of a day that came, which keeps it readable on
 * every fill, for every accent and in both looks.
 */
export const DAY_NUMBER_BACKING = "rounded-sm bg-ink/75 px-0.5 text-soft";
