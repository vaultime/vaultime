// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Tests of release-version.py, run by CI with `node --test`. Each runs the
// script on a copy of the files it reads, in a git repo of its own whose
// origin is a folder beside it, so no tag of the real one counts.

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, describe, it } from "node:test";

const ROOT = join(import.meta.dirname, "..");
const PYTHON = process.platform === "win32" ? "python" : "python3";
// Every file the script reads or writes.
const FILES = [
  "scripts/release-version.py",
  "apps/desktop/package.json",
  "apps/desktop/package-lock.json",
  "apps/desktop/src-tauri/Cargo.toml",
  "apps/desktop/src-tauri/Cargo.lock",
  "apps/desktop/src-tauri/tauri.conf.json",
  "apps/desktop/src/dev/mock-ipc.ts",
  "apps/api/Cargo.toml",
  "apps/api/Cargo.lock",
  "packaging/linux/com.vaultime.app.metainfo.xml",
  "deploy/server/.env.example",
  ".github/ISSUE_TEMPLATE/bug_report.yml",
];
const SERVER_ENV = "deploy/server/.env.example";
const BUG_REPORT = ".github/ISSUE_TEMPLATE/bug_report.yml";

const version = JSON.parse(readFileSync(join(ROOT, "apps/desktop/src-tauri/tauri.conf.json"), "utf8")).version;
const [major, minor, patch] = version.split(".").map(Number);
const next = `${major}.${minor}.${patch + 1}`;

/** A copy of the files at the current version, in a repo with an origin. */
function copy() {
  const root = mkdtempSync(join(tmpdir(), "vaultime-release-version-"));
  for (const file of FILES) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    cpSync(join(ROOT, file), join(root, file));
  }
  writeFileSync(join(root, "CHANGELOG.md"), `# Changelog\n\n## [Unreleased]\n\n## [${version}] - 2026-12-14\n`);
  const notes = join(root, "fastlane/metadata/android/en-US/changelogs");
  mkdirSync(notes, { recursive: true });
  // Tauri numbers an Android version as major * 1000000 + minor * 1000 + patch.
  for (const part of [version, next]) {
    const [a, b, c] = part.split(".").map(Number);
    writeFileSync(join(notes, `${a * 1_000_000 + b * 1_000 + c}.txt`), "Notes.\n");
  }
  const git = (...args) => execFileSync("git", args, { cwd: root, stdio: "ignore" });
  git("init", "-q");
  git("init", "-q", "--bare", join(root, "origin.git"));
  git("remote", "add", "origin", join(root, "origin.git"));
  return root;
}

/** Runs the script in the copy at `root`. */
function run(root, ...args) {
  return spawnSync(PYTHON, [join(root, "scripts/release-version.py"), ...args], { encoding: "utf8" });
}

describe("release-version", () => {
  const roots = [];
  after(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })));
  const fresh = () => {
    const root = copy();
    roots.push(root);
    return root;
  };

  it("passes at one version", () => {
    const result = run(fresh(), "--check", version);
    assert.equal(result.status, 0, result.stdout + result.stderr);
  });

  it("names a differing server version", () => {
    const root = fresh();
    const env = join(root, SERVER_ENV);
    writeFileSync(env, readFileSync(env, "utf8").replace(`#VAULTIME_VERSION=${version}`, "#VAULTIME_VERSION=0.0.1"));
    const result = run(root, "--check", version);
    assert.equal(result.status, 1);
    assert.match(result.stdout, /deploy\/server\/\.env\.example says 0\.0\.1/);
  });

  it("bump writes both new places", () => {
    const root = fresh();
    const result = run(root, next);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.match(readFileSync(join(root, SERVER_ENV), "utf8"), new RegExp(`^#VAULTIME_VERSION=${next}$`, "m"));
    assert.match(readFileSync(join(root, BUG_REPORT), "utf8"), new RegExp(`placeholder: "${next}"`));
    assert.equal(run(root, "--check", next).status, 0);
  });
});
