// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// How pages speak of a game's part of the time played. Every relation reads
// the core's split, which takes time games ran side by side once, so the
// parts of all games add up to the time played and never to more. A game's
// own time only says how long it ran, on a line without a bar of parts.

import { LAUNCHER_TOP_GAME_MIN_SHARE, MOSTLY_IN_MIN_SHARE, WEEK_TOP_GAME_MIN_SHARE } from "@/lib/constants";

/** `part` of `whole`, from 0 to 1, none of nothing. */
export function shareOf(part: number, whole: number): number {
  return whole > 0 ? Math.min(1, Math.max(0, part / whole)) : 0;
}

/** `part` of `whole` as a whole percent, 100 only for all of it, so a part never reads as the whole. */
export function percentOf(part: number, whole: number): number {
  const share = shareOf(part, whole);
  return share >= 1 ? 100 : Math.min(99, Math.round(share * 100));
}

/** A game's part of `whole` as a whole percent, for "took 42 %" beside a bar of parts. */
export function tookPercent(part: number, whole: number): number {
  return percentOf(part, whole);
}

/**
 * The part the game played most ranks by, beside the whole it is part of:
 * its part of the active time, or of the time played where no game was
 * active, as the core ranks the games.
 */
export function rankedPart(
  top: { activeMs: number; runtimeMs: number },
  whole: { activeMs: number; playedMs: number },
): { partMs: number; wholeMs: number; active: boolean } {
  return whole.activeMs > 0
    ? { partMs: top.activeMs, wholeMs: whole.activeMs, active: true }
    : { partMs: top.runtimeMs, wholeMs: whole.playedMs, active: false };
}

/** Whether a game's part is enough for "Most of it went to" in the week sentence. */
export function mostWentTo(part: number, whole: number): boolean {
  return shareOf(part, whole) >= WEEK_TOP_GAME_MIN_SHARE;
}

/** Whether `part` is all of `whole`, which only parts that add up to it can say. */
export function allOf(part: number, whole: number): boolean {
  return whole > 0 && shareOf(part, whole) >= 1;
}

/** Whether a game's part of a launcher's part is enough for "most of it in", more than half. */
export function mostOfLauncher(part: number, whole: number): boolean {
  return shareOf(part, whole) > LAUNCHER_TOP_GAME_MIN_SHARE;
}

/** Whether a game's part is enough for "mostly in" on the year card, more than half, so a tie never reads as mostly one. */
export function mostlyIn(part: number, whole: number): boolean {
  return shareOf(part, whole) > MOSTLY_IN_MIN_SHARE;
}
