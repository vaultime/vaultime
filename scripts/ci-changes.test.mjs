// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Tests of ci-changes.mjs, run by CI with `node --test`.

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";

import { AREAS, coreIncludes, plan, RULES } from "./ci-changes.mjs";

/** The areas the paths need, sorted, with the files the core includes. */
function areas(paths, included = new Set()) {
  return [...plan(paths, included).keys()].sort();
}

// A path for each rule, in the rules' order, and the areas it needs.
const SAMPLES = [
  [".github/workflows/release.yml", ["lint"]],
  [".github/actions/rust/action.yml", AREAS],
  ["scripts/ci-changes.test.mjs", AREAS],
  ["rust-toolchain.toml", AREAS],
  ["apps/desktop/src-tauri/AGENTS.md", ["frontend"]],
  ["apps/api/CLAUDE.md", ["frontend"]],
  [".github/ISSUE_TEMPLATE/bug_report.yml", ["frontend"]],
  [".github/linters/requirements.txt", ["lint"]],
  [".github/dependabot.yml", []],
  ["REUSE.toml", []],
  ["apps/api/Cargo.lock", ["api", "cloud", "frontend"]],
  ["apps/api/src/main.rs", ["api", "cloud"]],
  ["deploy/server/compose.yaml", ["api", "frontend"]],
  ["deploy/vps/install-site.sh", ["lint"]],
  ["apps/desktop/src/lib/bindings/Game.ts", ["android", "core", "frontend", "layout"]],
  ["apps/desktop/src-tauri/src/constants.rs", ["android", "cloud", "core", "frontend", "layout"]],
  ["apps/desktop/src-tauri/src/lib.rs", ["android", "cloud", "core", "frontend"]],
  ["apps/desktop/src/App.tsx", ["android", "frontend", "layout"]],
  ["scripts/layout-check.sh", ["layout", "lint"]],
  ["scripts/cloud-e2e.sh", ["cloud", "lint"]],
  ["scripts/linux-check/check.sh", ["core", "lint"]],
  ["scripts/third-party-notices.mjs", ["android", "frontend", "layout"]],
  ["scripts/action-shells.mjs", ["frontend", "lint"]],
  ["scripts/mac-clippy.sh", ["lint"]],
  ["scripts/release-version.py", ["frontend"]],
  ["packaging/android/smoke-test.sh", ["android", "lint"]],
  ["packaging/linux/com.vaultime.app.metainfo.xml", ["frontend"]],
  ["packaging/windows/vaultime.wxs", ["lint"]],
  ["assets/screenshots/home.png", ["frontend", "layout"]],
  ["docs/site/index.html", ["frontend"]],
  ["README.md", ["frontend"]],
];

describe("ci-changes", () => {
  it("maps every sample path", () => {
    for (const [path, expected] of SAMPLES) {
      assert.deepEqual(areas([path]), [...expected].sort(), path);
    }
  });

  it("covers each rule", () => {
    const used = new Set(SAMPLES.map(([path]) => RULES.find(([pattern]) => pattern.test(path))));
    for (const rule of RULES) {
      assert.ok(used.has(rule), `no sample path for the rule ${rule[0]}`);
    }
  });

  it("runs everything for unknown paths", () => {
    assert.deepEqual(areas(["something-new/file.txt"]), [...AREAS].sort());
  });

  it("runs the core for includes", () => {
    const docs = "docs/site/docs/troubleshooting.md";
    assert.deepEqual(areas([docs], new Set([docs])), ["core", "frontend"]);
  });

  it("names an area's first path", () => {
    const why = plan(["apps/api/Cargo.toml", "apps/api/src/main.rs"]);
    assert.equal(why.get("api"), "apps/api/Cargo.toml");
  });

  describe("coreIncludes", () => {
    const root = mkdtempSync(join(tmpdir(), "vaultime-ci-changes-"));
    after(() => rmSync(root, { recursive: true, force: true }));

    it("finds files outside the core", () => {
      const folder = join(root, "apps/desktop/src-tauri/src/lock");
      mkdirSync(folder, { recursive: true });
      writeFileSync(
        join(folder, "mod.rs"),
        [
          'const QUIT: &str = include_str!("../../../../../docs/site/docs/troubleshooting.md");',
          'const ICON: &[u8] = include_bytes!( "../../icons/icon.png" );',
        ].join("\n"),
      );
      assert.deepEqual([...coreIncludes(root)], ["docs/site/docs/troubleshooting.md"]);
    });

    it("reads the real core's docs", () => {
      assert.ok(coreIncludes().has("docs/site/docs/platforms.md"));
    });
  });
});
