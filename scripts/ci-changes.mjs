// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Works out which areas of CI a pull request needs, from the files it
// changes, so a change to the docs never waits for the emulator. Each area
// gates jobs of ci.yml. A path no rule knows runs every area, as do pushes
// to main, manual runs and the release, which pass --all. A file the core
// compiles in, like a page of the docs a test reads, runs the core too.
//   node scripts/ci-changes.mjs <base> <head>
//   node scripts/ci-changes.mjs --all
// It prints `area=true` or `area=false` for each area, into GITHUB_OUTPUT
// when that is set, and what it found into GITHUB_STEP_SUMMARY.

import { execFileSync } from "node:child_process";
import { appendFileSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, posix, relative, sep } from "node:path";
import { pathToFileURL } from "node:url";

const ROOT = join(import.meta.dirname, "..");

/** The areas, each gating the jobs of ci.yml named after it. */
export const AREAS = [
  // Frontend: the pages' checks, the script tests and the website.
  "frontend",
  // The layout checks of the pages in each engine.
  "layout",
  // The desktop core on every platform and its clippy for Android.
  "core",
  // The cloud round trip of the core against the server image.
  "cloud",
  // The Android app in the emulator.
  "android",
  // The server's checks and tests.
  "api",
  // Shell scripts and workflows.
  "lint",
];

const ALL = AREAS;

// The first rule whose pattern matches a path gives the areas it needs.
// The tests give each rule a sample path.
export const RULES = [
  // The release workflows run nothing in a pull request.
  [/^\.github\/workflows\/(release|server-image)\.yml$/, ["lint"]],
  [/^\.github\/(workflows|actions)\//, ALL],
  [/^scripts\/ci-changes(\.test)?\.mjs$/, ALL],
  [/^rust-toolchain\.toml$/, ALL],
  // The script tests check every guide.
  [/(^|\/)AGENTS\.md$/, ["frontend"]],
  // Which would take the guides' place, as the script tests check.
  [/(^|\/)CLAUDE(\.local)?\.md$/, ["frontend"]],
  // The release script writes the version into the bug report.
  [/^\.github\/ISSUE_TEMPLATE\//, ["frontend"]],
  [/^\.github\/linters\//, ["lint"]],
  [/^\.github\/dependabot\.yml$/, []],
  // The Licenses job runs for every change.
  [/^(LICENSES\/|LICENSE$|REUSE\.toml$)/, []],
  // The release script writes the server's version, which its test checks.
  [/^apps\/api\/Cargo\.(toml|lock)$/, ["api", "cloud", "frontend"]],
  [/^apps\/api\//, ["api", "cloud"]],
  [/^deploy\/server\//, ["api", "frontend"]],
  [/^deploy\/vps\//, ["lint"]],
  // Written by the core's tests, which fail when the committed ones differ.
  [/^apps\/desktop\/src\/lib\/bindings\//, ["frontend", "layout", "core", "android"]],
  // The layout checks compare the windows' sizes with the core's.
  [/^apps\/desktop\/src-tauri\/src\/constants\.rs$/, ["frontend", "layout", "core", "cloud", "android"]],
  // The pages' tests read the core's constants and commands.
  [/^apps\/desktop\/(src-tauri|\.cargo)\//, ["frontend", "core", "cloud", "android"]],
  [/^apps\/desktop\//, ["frontend", "layout", "android"]],
  [/^scripts\/layout-check\.sh$/, ["layout", "lint"]],
  [/^scripts\/(cloud-e2e|docker-worktree)\.sh$/, ["cloud", "lint"]],
  [/^scripts\/linux-check\//, ["core", "lint"]],
  // The sample pages and the Android build write the notices with it.
  [/^scripts\/third-party-notices\.mjs$/, ["frontend", "layout", "android"]],
  // The lint job checks the actions' bash steps with it.
  [/^scripts\/action-shells(\.test)?\.mjs$/, ["frontend", "lint"]],
  [/^scripts\/[^/]+\.sh$/, ["lint"]],
  [/^scripts\//, ["frontend"]],
  [/^packaging\/android\//, ["android", "lint"]],
  // The release script writes the version into it.
  [/^packaging\/linux\/com\.vaultime\.app\.metainfo\.xml$/, ["frontend"]],
  [/^packaging\//, ["lint"]],
  // The sample pages show the made-up covers and screenshots.
  [/^assets\//, ["frontend", "layout"]],
  [/^(docs|fastlane)\//, ["frontend"]],
  [/^[^/]+\.md$/, ["frontend"]],
];

// Where the core's sources are, whose include_str! and include_bytes!
// name files it compiles in.
const CORE_SOURCES = ["apps/desktop/src-tauri/src", "apps/desktop/src-tauri/build.rs"];
const INCLUDE = /include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)/g;

/** The areas the change of one path needs, by the rules. */
export function areasOf(path) {
  for (const [pattern, areas] of RULES) {
    if (pattern.test(path)) return areas;
  }
  return ALL;
}

/** Every file below `path`, `path` itself when it is a file, none when it is missing. */
function filesBelow(path) {
  let entries;
  try {
    entries = readdirSync(path, { withFileTypes: true });
  } catch (error) {
    if (error.code === "ENOENT") return [];
    if (error.code === "ENOTDIR") return [path];
    throw error;
  }
  return entries.flatMap((entry) => filesBelow(join(path, entry.name)));
}

/** The repo paths of the files outside its folder the core compiles in. */
export function coreIncludes(root = ROOT) {
  const included = new Set();
  for (const source of CORE_SOURCES.flatMap((path) => filesBelow(join(root, path)))) {
    if (!source.endsWith(".rs")) continue;
    for (const [, target] of readFileSync(source, "utf8").matchAll(INCLUDE)) {
      const path = relative(root, join(dirname(source), target)).split(sep).join(posix.sep);
      if (!path.startsWith("apps/desktop/src-tauri/")) included.add(path);
    }
  }
  return included;
}

/** Which areas the changed paths need, each with the first path that needs it. */
export function plan(paths, included = new Set()) {
  const why = new Map();
  for (const path of paths) {
    const areas = included.has(path) ? [...areasOf(path), "core"] : areasOf(path);
    for (const area of areas) {
      if (!why.has(area)) why.set(area, path);
    }
  }
  return why;
}

/** The paths that differ between two commits, renames as both paths. */
function changedPaths(base, head) {
  const out = execFileSync("git", ["diff", "--name-only", "--no-renames", "-z", base, head], {
    cwd: ROOT,
    encoding: "utf8",
  });
  return out.split("\0").filter(Boolean);
}

/** What the summary says of an area. */
function reason(why, area) {
  if (!why.has(area)) return "skipped";
  return why.get(area) === null ? "runs" : `runs, for \`${why.get(area)}\``;
}

function main(args) {
  let why;
  let note;
  if (args.length === 2) {
    try {
      const paths = changedPaths(args[0], args[1]);
      why = plan(paths, coreIncludes());
      note = `${paths.length} changed files`;
    } catch (error) {
      console.log(`::warning::The changes could not be read, so every area runs: ${error.message}`);
    }
  } else if (!(args.length === 1 && args[0] === "--all")) {
    console.error("usage: ci-changes.mjs <base> <head> | --all");
    process.exit(1);
  }
  if (!why) {
    why = new Map(AREAS.map((area) => [area, null]));
    note ??= "every area runs";
  }
  const lines = AREAS.map((area) => `${area}=${why.has(area)}`);
  console.log(lines.join("\n"));
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `${lines.join("\n")}\n`);
  if (process.env.GITHUB_STEP_SUMMARY) {
    const rows = AREAS.map((area) => `| ${area} | ${reason(why, area)} |`);
    const summary = [`### Areas of this run (${note})`, "", "| Area | |", "| --- | --- |", ...rows, ""];
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary.join("\n")}\n`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2));
}
