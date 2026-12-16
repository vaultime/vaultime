// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { keepEntries, keepFields, keepItems, sameData } from "./kept";

describe("sameData", () => {
  it("compares plain data deeply", () => {
    expect(sameData({ a: [1, { b: "x" }], c: null }, { a: [1, { b: "x" }], c: null })).toBe(true);
    expect(sameData({ a: [1, 2] }, { a: [1, 2, 3] })).toBe(false);
    expect(sameData({ a: 1 }, { a: 1, b: undefined })).toBe(false);
    expect(sameData([1], { 0: 1 })).toBe(false);
  });

  it("compares other objects by identity", () => {
    // A set or a date holds what its fields do not show.
    expect(sameData(new Set([1]), new Set([2]))).toBe(false);
    const day = new Date(2026, 0, 1);
    expect(sameData(day, day)).toBe(true);
  });
});

describe("keeping values", () => {
  it("keeps fields that hold the same", () => {
    const previous = { title: "Hades", tint: { colors: ["red"] }, runtimeMs: 60 };
    const next = { title: "Hades", tint: { colors: ["red"] }, runtimeMs: 120 };
    const kept = keepFields(previous, next);
    expect(kept).toEqual(next);
    expect(kept.tint).toBe(previous.tint);
    expect(keepFields(previous, { ...previous, tint: { colors: ["red"] } })).toBe(previous);
  });

  it("keeps items by their key", () => {
    // Only the running game's time moved, and the list came in another order.
    const previous = [
      { id: "a", ms: 1 },
      { id: "b", ms: 2 },
    ];
    const kept = keepItems(previous, [{ id: "b", ms: 2 }, { id: "a", ms: 5 }], (item) => item.id);
    expect(kept[0]).toBe(previous[1]);
    expect(kept[1]).toEqual({ id: "a", ms: 5 });
    expect(keepItems(previous, previous.map((item) => ({ ...item })), (item) => item.id)).toBe(previous);
  });

  it("keeps a map of the same entries", () => {
    const previous = new Map([["a", { title: "Hades" }]]);
    expect(keepEntries(previous, new Map([["a", { title: "Hades" }]]))).toBe(previous);
    const renamed = new Map([["a", { title: "Hades II" }]]);
    expect(keepEntries(previous, renamed)).toBe(renamed);
  });
});
