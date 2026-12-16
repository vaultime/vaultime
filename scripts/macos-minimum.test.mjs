// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Checks that every page naming the oldest macOS Vaultime runs on names the
// one the app is built for, the minimumSystemVersion of tauri.conf.json.
// Run by CI with `node --test`. Pages give it with its minor version, like
// "macOS 13.3 and later", which keeps it apart from notes on newer ones,
// like "On macOS 15 and later".

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it } from "node:test";

const ROOT = join(import.meta.dirname, "..");
// The pages that name the oldest macOS.
const PAGES = ["README.md", "docs/site/docs/getting-started.md", "docs/site/docs/platforms.md", "docs/site/index.html"];
// A macOS version with its minor part, and what follows a minimum.
const MINIMUM = /macOS (\d+\.\d+) (?:and|or) later/g;

const config = JSON.parse(readFileSync(join(ROOT, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"));
const oldest = config.bundle.macOS.minimumSystemVersion;

describe("the oldest macOS", () => {
  for (const page of PAGES) {
    it(`agrees in ${page}`, () => {
      const named = [...readFileSync(join(ROOT, page), "utf8").matchAll(MINIMUM)].map((match) => match[1]);
      assert.ok(named.length > 0, `${page} names no "macOS ${oldest} and later" or "or later"`);
      assert.deepEqual(new Set(named), new Set([oldest]), `${page} names macOS ${named.join(", ")}, the app needs ${oldest}`);
    });
  }
});
