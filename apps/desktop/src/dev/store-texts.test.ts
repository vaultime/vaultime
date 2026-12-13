// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { version } from "../../src-tauri/tauri.conf.json";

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

  it("fit store limits and style", () => {
    // The project's style allows no long dashes.
    for (const [name, text] of Object.entries(texts)) {
      const limit = LIMITS.find(([pattern]) => pattern.test(name));
      expect(limit, name).toBeDefined();
      expect(text.trimEnd().length, name).toBeLessThanOrEqual(limit![1]);
      expect(text, name).not.toMatch(/[\u2013\u2014]/);
    }
  });

  // Tauri numbers an Android version as major * 1000000 + minor * 1000 + patch,
  // and every release from the first Android one, 0.8.0, has its notes.
  it("have notes for this version", () => {
    const [major, minor, patch] = version.split(".").map(Number);
    if (major === 0 && minor < 8) return;
    const code = major * 1_000_000 + minor * 1_000 + patch;
    const notes = Object.keys(texts).filter((name) => name.endsWith(`/changelogs/${code}.txt`));
    expect(notes, `changelogs/${code}.txt for ${version}`).not.toEqual([]);
  });
});
