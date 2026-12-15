// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { findWords, foldText, matchesGame, matchesSearch, searchWords, snippetOf, type SnippetPart } from "./search";

describe("matchesSearch", () => {
  it("matches everything for an empty query", () => {
    expect(matchesSearch("Elden Ring", "")).toBe(true);
    expect(matchesSearch("Elden Ring", "   ")).toBe(true);
  });

  it("ignores case, accents, word order", () => {
    expect(matchesSearch("Pokémon Legends: Z-A", "pokemon")).toBe(true);
    expect(matchesSearch("Elden Ring", "ring ELDEN")).toBe(true);
  });

  it("needs every word", () => {
    expect(matchesSearch("Elden Ring", "elden souls")).toBe(false);
  });

  it("reads a final sigma as any", () => {
    expect(matchesSearch("ΟΔΟΣ", "οδος")).toBe(true);
    expect(matchesSearch("Οδός", "ΟΔΟΣ")).toBe(true);
  });
});

/** The parts of `text` that `query` marks. */
const marked = (text: string, query: string) =>
  (findWords(foldText(text), searchWords(query)) ?? []).map(({ start, end }) => text.slice(start, end));

describe("findWords", () => {
  it("marks letters through folding", () => {
    // A Korean syllable folds to three units, an accent apart from its letter to none.
    expect(marked("İstanbul at night", "ista")).toEqual(["İsta"]);
    expect(marked("Cafe\u0301 by the bridge", "cafe")).toEqual(["Cafe\u0301"]);
    expect(marked("Pokémon Gold", "POKEMON")).toEqual(["Pokémon"]);
    expect(marked("한국어 노트", "국어")).toEqual(["국어"]);
    expect(marked("🎮 Level 3", "level")).toEqual(["Level"]);
  });

  it("marks each word once", () => {
    // Each where it is first found, in the order of the text.
    expect(marked("The boss, then the boss again", "boss the")).toEqual(["The", "boss"]);
  });

  it("joins words that touch", () => {
    expect(marked("lanternbrook", "lantern brook tern")).toEqual(["lanternbrook"]);
  });

  it("needs every word", () => {
    expect(findWords(foldText("The lantern quest"), searchWords("lantern bridge"))).toBeNull();
    expect(findWords(foldText("The lantern quest"), searchWords("  "))).toBeNull();
  });
});

/** A snippet as text, its marks in brackets. */
const shown = (parts: SnippetPart[]) => parts.map((part) => (part.mark ? `[${part.text}]` : part.text)).join("");
const snippet = (text: string, query: string, graphemes = 30, lead = 10) =>
  shown(snippetOf(text, findWords(foldText(text), searchWords(query))!, graphemes, lead));

describe("snippetOf", () => {
  it("keeps a short note whole", () => {
    expect(snippet("Lit every lantern", "lantern")).toBe("Lit every [lantern]");
  });

  it("cuts at spaces", () => {
    const text = "Left off at the bridge in the marsh, the lantern quest is still open and the boss waits";
    expect(snippet(text, "lantern")).toBe("\u2026the [lantern] quest is\u2026");
  });

  it("marks every word in it", () => {
    const text = "Left off at the bridge in the marsh, the lantern quest is still open and the boss waits";
    expect(snippet(text, "quest lantern")).toBe("\u2026the [lantern] [quest] is\u2026");
  });

  it("reaches the end of a note", () => {
    // A match near the end shows the end, and more before it.
    const text = "Left off at the bridge in the marsh, the lantern quest is still open and the boss waits";
    expect(snippet(text, "waits")).toBe("\u2026still open and the boss [waits]");
  });

  it("shows a long match whole", () => {
    const text = `Some words before ${"a".repeat(40)} and after`;
    expect(snippet(text, "a".repeat(40))).toBe(`\u2026[${"a".repeat(40)}]\u2026`);
  });

  it("counts letters as read", () => {
    // No space to cut at: an accent stays with its letter, a joined emoji whole.
    const accented = `${"e\u0301".repeat(20)}${"y".repeat(20)}`;
    const marks = findWords(foldText(accented), ["yy"])!;
    expect(shown(snippetOf(accented, marks, 12, 3))).toBe(`\u2026${"e\u0301".repeat(3)}[yy]${"y".repeat(7)}\u2026`);
    const family = "\u{1F468}\u200D\u{1F469}\u200D\u{1F467}";
    const joined = `yy${"x".repeat(9)}${family}${"x".repeat(20)}`;
    expect(shown(snippetOf(joined, [{ start: 0, end: 2 }], 12, 3))).toBe(`[yy]${"x".repeat(9)}${family}\u2026`);
  });

  it("marks whole letters", () => {
    // A fold finds one of the two letters of a flag.
    const flag = "\u{1F1E9}\u{1F1EA}";
    expect(shown(snippetOf(`Home ${flag}`, [{ start: 5, end: 7 }], 30, 10))).toBe(`Home [${flag}]`);
  });
});

describe("matchesGame", () => {
  it("finds game by linked install", () => {
    // The install counts as the game and carries a title of its own.
    expect(matchesGame("The Witcher 3", ["The Witcher 3 GOTY"], "goty")).toBe(true);
    expect(matchesGame("The Witcher 3", [], "goty")).toBe(false);
    expect(matchesGame("The Witcher 3", [], "")).toBe(true);
  });
});
