// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { GameSummary } from "@/features/library/library-context";
import { tintForTitle } from "@/lib/game-tint";
import { gameArt, gameInFront } from "./game-in-front";

function summary(id: string, lastPlayedAt: string | null): GameSummary {
  return { game: { id, title: id }, lastPlayedAt, cover: `/thumbs/${id}.jpg`, art: `/covers/${id}.jpg` } as unknown as GameSummary;
}

const recent = summary("recent", "2026-11-16T20:00:00Z");
const older = summary("older", "2026-11-01T20:00:00Z");
const hidden = summary("hidden", "2026-11-17T09:00:00Z");
const fresh = summary("fresh", null);

describe("gameInFront", () => {
  it("prefers the game on page", () => {
    // A hidden game a page is about counts too.
    expect(gameInFront([recent, older, hidden], [recent, older], new Set(), "hidden")).toBe(hidden);
    expect(gameInFront([recent], [recent], new Set(), "gone")).toBeNull();
  });

  it("lights only with cover art", () => {
    const withArt = { ...recent, tint: { ...tintForTitle("recent"), lightness: 0.4 } };
    expect(gameArt(withArt)).toEqual({ cover: "/covers/recent.jpg", colors: withArt.tint.colors, lightness: 0.4 });
    const titleOnly = { ...older, cover: null, art: null, tint: tintForTitle("older") };
    expect(gameArt(titleOnly)).toEqual({ cover: null, colors: [], lightness: null });
    expect(gameArt(null)).toBeNull();
  });

  it("prefers the game playing", () => {
    // Else it is the game played last, as Home shows it.
    expect(gameInFront([fresh, recent, older], [fresh, recent, older], new Set(["older"]), undefined)).toBe(older);
    expect(gameInFront([fresh, recent, older], [fresh, recent, older], new Set(), undefined)).toBe(recent);
    expect(gameInFront([fresh], [fresh], new Set(), undefined)).toBeNull();
  });

  it("prefers the picked library game", () => {
    // Only off a game page, and only while the picked game is in the library.
    const all = [fresh, recent, older];
    expect(gameInFront(all, all, new Set(["recent"]), undefined, "older")).toBe(older);
    expect(gameInFront(all, all, new Set(), "recent", "older")).toBe(recent);
    expect(gameInFront(all, all, new Set(), undefined, "removed")).toBe(recent);
  });

  it("skips a picked game once hidden", () => {
    expect(gameInFront([recent, hidden], [recent], new Set(), undefined, "hidden")).toBe(recent);
  });
});
