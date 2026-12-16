// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The sizes a mark's seal is drawn at, in pixels, kept together, as the
// dial's ticks show only from SEAL_TICKS_MIN_PX on.

/** Under this the dial's ticks would blur into the ring, so a seal goes without them. */
export const SEAL_TICKS_MIN_PX = 34;

/** The seal under a line, a little smaller than its cover, large enough for three figures without the ticks. */
export const ROW_SEAL_PX = 28;

/**
 * The seal beside the mark in Home's header, a little larger than those
 * under the journal's lines, as its words are: the smallest that keeps the
 * dial's ticks.
 */
export const HERO_SEAL_PX = SEAL_TICKS_MIN_PX;

/** A seal on a game page's line of marks, large enough for its dial's ticks. */
export const SHELF_SEAL_PX = 52;
