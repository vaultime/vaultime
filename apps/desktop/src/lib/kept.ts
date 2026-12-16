// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Values kept from one render to the next while what they hold stays the
// same, so the parts of the pages that memoize on them draw again only for
// a change, as the minute read of a running game changes that game alone.

import { useState } from "react";

/** Whether `value` is a list or an object of fields, which `sameData` looks into. */
function isPlain(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null) return false;
  const kind = Object.getPrototypeOf(value);
  return Array.isArray(value) || kind === Object.prototype || kind === null;
}

/**
 * Whether two values hold the same as plain data: text, numbers, lists and
 * objects of fields. Anything else, like a set or a date, is the same only
 * as the same object.
 */
export function sameData(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!isPlain(a) || !isPlain(b) || Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length && keys.every((key) => Object.hasOwn(b, key) && sameData(a[key], b[key]))
  );
}

/**
 * `next`, with each field that holds the same as in `previous` taken from
 * `previous`, or `previous` itself when every field does.
 */
export function keepFields<T extends object>(previous: T, next: T): T {
  if (sameData(previous, next)) return previous;
  const kept = { ...next };
  for (const key of Object.keys(next) as (keyof T)[]) {
    if (Object.hasOwn(previous, key) && sameData(previous[key], next[key])) kept[key] = previous[key];
  }
  return kept;
}

/**
 * `next`, each item kept against the item of `previous` with the same key
 * by `keepFields`, or `previous` itself when every item is kept and they
 * stand in the same order.
 */
export function keepItems<T extends object>(previous: T[], next: T[], keyOf: (item: T) => string): T[] {
  const before = new Map(previous.map((item) => [keyOf(item), item]));
  const kept = next.map((item) => {
    const was = before.get(keyOf(item));
    return was === undefined ? item : keepFields(was, item);
  });
  return kept.length === previous.length && kept.every((item, index) => item === previous[index]) ? previous : kept;
}

/** `next`, or `previous` when it holds as many entries and each holds the same. */
export function keepEntries<K, V>(previous: ReadonlyMap<K, V>, next: ReadonlyMap<K, V>): ReadonlyMap<K, V> {
  if (previous.size !== next.size) return next;
  for (const [key, value] of next) {
    if (!previous.has(key) || !sameData(previous.get(key), value)) return next;
  }
  return previous;
}

/**
 * `next`, kept by `keep` against what this returned in the render before,
 * so its parts stay the same objects while they hold the same.
 */
export function useKept<T>(next: T, keep: (previous: T, next: T) => T): T {
  const [kept, setKept] = useState({ from: next, value: next });
  if (kept.from === next) return kept.value;
  const value = keep(kept.value, next);
  setKept({ from: next, value });
  return value;
}
