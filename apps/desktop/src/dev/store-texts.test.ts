// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";

// The store texts of the Android app, in the layout F-Droid reads.
const texts = import.meta.glob<string>("../../../../fastlane/metadata/android/*/**/*.txt", {
  query: "?raw",
  import: "default",
  eager: true,
});

// The longest text each file may hold, as F-Droid and the stores that read it cut longer ones.
const LIMITS: [RegExp, number][] = [
  [/\/title\.txt$/, 50],
  [/\/short_description\.txt$/, 80],
  [/\/full_description\.txt$/, 4000],
  [/\/changelogs\/\d+\.txt$/, 500],
];

describe("store texts", () => {
  it("are there for every kind", () => {
    const names = Object.keys(texts);
    for (const [pattern] of LIMITS) expect(names.some((name) => pattern.test(name)), String(pattern)).toBe(true);
  });

  it("fit the limits of the stores and keep the style of the project", () => {
    for (const [name, text] of Object.entries(texts)) {
      const limit = LIMITS.find(([pattern]) => pattern.test(name));
      expect(limit, name).toBeDefined();
      expect(text.trimEnd().length, name).toBeLessThanOrEqual(limit![1]);
      expect(text, name).not.toMatch(/[\u2013\u2014]/);
    }
  });
});
