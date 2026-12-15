// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * Lowercase and without accents, so "pokemon" finds "Pokémon". A final
 * sigma reads as any other, so text folds the same as a whole or letter by
 * letter, as `foldText` folds it.
 */
function fold(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().replace(/ς/g, "σ");
}

/** The words of a query, folded as a search folds them, none for an empty one. */
export function searchWords(query: string): string[] {
  return fold(query).split(/\s+/).filter(Boolean);
}

/** True when every word of `query` is somewhere in `text`. An empty query matches everything. */
export function matchesSearch(text: string, query: string): boolean {
  const haystack = fold(text);
  return searchWords(query).every((word) => haystack.includes(word));
}

/** Whether a game's title or another title it has, like that of a second install, matches the query. */
export function matchesGame(title: string, otherTitles: string[], query: string): boolean {
  return [title, ...otherTitles].some((text) => matchesSearch(text, query));
}

/** A stretch of a text, from `start` up to `end`, in its UTF-16 units. */
export interface TextRange {
  start: number;
  end: number;
}

/** A text folded for search once, with where each folded unit came from, so a match can be marked in the text. */
export interface FoldedText {
  text: string;
  folded: string;
  /** For each unit of `folded`, the stretch of `text` its letter came from. */
  from: TextRange[];
}

/**
 * `text` folded as a search folds it, letter by letter, so a fold that
 * changes the length, like a Korean syllable, which folds to the letters
 * it is made of, or an accent apart from its letter, still leads back to
 * the letters it came from. What folds to nothing, like such
 * an accent, belongs to the letter before it, so a mark keeps them together.
 */
export function foldText(text: string): FoldedText {
  let folded = "";
  const from: TextRange[] = [];
  let at = 0;
  let last: TextRange | null = null;
  for (const letter of text) {
    const part = fold(letter);
    const range: TextRange = { start: at, end: at + letter.length };
    if (!part && last) last.end = range.end;
    for (let unit = 0; unit < part.length; unit += 1) from.push(range);
    if (part) last = range;
    folded += part;
    at += letter.length;
  }
  return { text, folded, from };
}

/**
 * Where each of `words`, a query's words as `searchWords` folds them, is
 * first found in `text`, in order and with stretches that touch joined,
 * null where a word is missing or there are none.
 */
export function findWords(text: FoldedText, words: string[]): TextRange[] | null {
  if (words.length === 0) return null;
  const found: TextRange[] = [];
  for (const word of words) {
    const at = text.folded.indexOf(word);
    if (at < 0) return null;
    found.push({ start: text.from[at].start, end: text.from[at + word.length - 1].end });
  }
  found.sort((a, b) => a.start - b.start);
  return found.reduce<TextRange[]>((joined, range) => {
    const last = joined.at(-1);
    if (last && range.start <= last.end) last.end = Math.max(last.end, range.end);
    else joined.push({ ...range });
    return joined;
  }, []);
}

/** A run of a snippet, marked where it matched. */
export interface SnippetPart {
  text: string;
  mark: boolean;
}

const ELLIPSIS = "…";
const SPACE = /\s/;
/** Splits a text into the letters a reader sees: a letter with its accents, a joined emoji whole. */
const GRAPHEMES = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/**
 * About `graphemes` letters of `text`, as a reader counts them, around the
 * first of `matches`, at most `lead` of them before it, cut at spaces where
 * one is near, with an ellipsis where it was cut and the matches marked. A
 * cut or a mark never parts a letter from its accents or a joined emoji. A
 * text that fits is whole.
 */
export function snippetOf(text: string, matches: TextRange[], graphemes: number, lead: number): SnippetPart[] {
  // Where each letter begins in the text's units, and where the text ends.
  const bounds = [...GRAPHEMES.segment(text)].map((segment) => segment.index);
  bounds.push(text.length);
  const count = bounds.length - 1;
  // The letter that holds a unit, and the first letter that begins at or after one.
  const holding = (unit: number) => bounds.findLastIndex((bound) => bound <= unit);
  const from = (unit: number) => bounds.findIndex((bound) => bound >= unit);
  const space = (letter: number) => SPACE.test(text[bounds[letter]]);
  let start = 0;
  let end = count;
  if (count > graphemes) {
    const match = matches[0] ?? { start: 0, end: 0 };
    const first = { start: holding(match.start), end: from(match.end) };
    start = Math.max(0, Math.min(first.start - lead, count - graphemes));
    // A match longer than the rest of the room starts the snippet.
    if (first.end > start + graphemes) start = first.start;
    end = Math.min(count, Math.max(start + graphemes, first.end));
    // At a space after the cut and before the match, and at the last space before the cut after it.
    if (start > 0 && !space(start - 1)) {
      let letter = start;
      while (letter < first.start && !space(letter)) letter += 1;
      if (letter < first.start) start = letter + 1;
    }
    if (end < count && !space(end)) {
      let letter = end - 1;
      while (letter >= Math.max(first.end, start) && !space(letter)) letter -= 1;
      if (letter >= Math.max(first.end, start)) end = letter;
    }
    const cutStart = start > 0;
    const cutEnd = end < count;
    while (cutStart && start < end && space(start)) start += 1;
    while (cutEnd && end > start && space(end - 1)) end -= 1;
  }
  const last = bounds[end];
  const parts: SnippetPart[] = start > 0 ? [{ text: ELLIPSIS, mark: false }] : [];
  let at = bounds[start];
  for (const match of matches) {
    // Whole letters, as a fold finds one letter of a few a reader sees as one.
    const markFrom = Math.max(bounds[holding(match.start)], at);
    const markTo = Math.min(bounds[from(match.end)], last);
    if (markFrom >= markTo) continue;
    if (markFrom > at) parts.push({ text: text.slice(at, markFrom), mark: false });
    parts.push({ text: text.slice(markFrom, markTo), mark: true });
    at = markTo;
  }
  if (at < last) parts.push({ text: text.slice(at, last), mark: false });
  if (end < count) parts.push({ text: ELLIPSIS, mark: false });
  return parts;
}
