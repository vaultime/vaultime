// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Checks of the agent guides, run by CI with `node --test`: the root
// AGENTS.md and the AGENTS.md of each area next to its code. Claude Code
// reads AGENTS.md only while no CLAUDE.md or CLAUDE.local.md lies in the
// working folder or above it, warns at start for a guide past its limit
// and cuts a file it loads later.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, posix } from "node:path";
import { describe, it } from "node:test";

const ROOT = join(import.meta.dirname, "..");
// Where Claude Code starts to warn for a file it loads at every start.
const ROOT_GUIDE_MAX_CHARS = 40_000;
// Lines the root guide keeps below, so it stays a read of a few minutes and
// the next rule added there moves another one out first.
const ROOT_GUIDE_MAX_LINES = 200;
// Half of the 40,000 characters at which Claude Code cuts a file it loads
// on demand, so an area's guide splits long before it loses its end.
const AREA_GUIDE_MAX_CHARS = 20_000;
// A backticked path that names a guide.
const GUIDE_PATH = /`([^`\s]*AGENTS\.md)`/g;
// A folder the root's layout block marks as holding an area guide.
const MARKED_FOLDER = /([\w.\-/]+)\/ \*/g;
// Files that switch Claude Code from AGENTS.md to CLAUDE.md files.
const CLAUDE_FILES = new Set(["CLAUDE.md", "CLAUDE.local.md"]);
// The folder of path-scoped rules the area guides took the place of.
const RULES_FOLDER = ".claude/rules";

/** The files git tracks, from the repo root. */
function trackedFiles() {
  return execFileSync("git", ["ls-files", "-z"], { cwd: ROOT, encoding: "utf8" }).split("\0").filter(Boolean);
}

/** The length of `text` as a Windows checkout holds it, with CRLF line ends. */
function crlfLength(text) {
  return text.replace(/\r?\n/g, "\r\n").length;
}

/** The guides of the areas, tracked or new, as paths from the repo root. */
function areaGuides() {
  return execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
    cwd: ROOT,
    encoding: "utf8",
  })
    .split("\0")
    .filter((path) => posix.basename(path) === "AGENTS.md" && path !== "AGENTS.md" && existsSync(join(ROOT, path)))
    .sort();
}

/** The area guides in the folders above `guide`, nearest last. */
function guidesAbove(guide, guides) {
  const folder = posix.dirname(guide);
  return guides.filter((other) => other !== guide && folder.startsWith(`${posix.dirname(other)}/`));
}

/** The folders the layout block of the root guide marks with `*`. */
function markedFolders(root) {
  const block = /## Layout and rules by area[\s\S]*?```text\r?\n([\s\S]*?)```/.exec(root)?.[1] ?? "";
  return [...block.matchAll(MARKED_FOLDER)].map(([, folder]) => folder);
}

/** Every path to a guide that `text` names in backticks, from the repo root. */
function namedGuides(text, guide) {
  return [...text.matchAll(GUIDE_PATH)].map(([, path]) =>
    path.startsWith("./") || path.startsWith("../") ? posix.join(posix.dirname(guide), path) : path,
  );
}

describe("AGENTS.md", () => {
  it("stays under the limit", () => {
    const text = readFileSync(join(ROOT, "AGENTS.md"), "utf8");
    const chars = crlfLength(text);
    assert.ok(chars < ROOT_GUIDE_MAX_CHARS, `AGENTS.md holds ${chars} characters, ${ROOT_GUIDE_MAX_CHARS} at most`);
    const lines = text.split(/\r?\n/).length - (text.endsWith("\n") ? 1 : 0);
    assert.ok(lines < ROOT_GUIDE_MAX_LINES, `AGENTS.md holds ${lines} lines, fewer than ${ROOT_GUIDE_MAX_LINES} please`);
  });

  it("no tracked CLAUDE.md", () => {
    const found = trackedFiles().filter((path) => CLAUDE_FILES.has(posix.basename(path)));
    assert.deepEqual(found, [], "a CLAUDE.md or CLAUDE.local.md turns off every AGENTS.md in Claude Code");
  });

  it("no rules folder", () => {
    const found = trackedFiles().filter((path) => path.startsWith(`${RULES_FOLDER}/`));
    assert.deepEqual(found, [], `rules go into the AGENTS.md of their area, not ${RULES_FOLDER}`);
  });
});

describe("area guides", () => {
  const guides = areaGuides();
  const root = readFileSync(join(ROOT, "AGENTS.md"), "utf8");
  const read = (guide) => readFileSync(join(ROOT, guide), "utf8");

  it("the root marks each", () => {
    const marked = markedFolders(root);
    const marks = (guide, folder) => `/${posix.dirname(guide)}`.endsWith(`/${folder}`);
    for (const guide of guides) {
      assert.ok(marked.some((folder) => marks(guide, folder)), `the layout block of AGENTS.md does not mark ${guide}`);
    }
    for (const folder of marked) {
      const meant = guides.filter((guide) => marks(guide, folder));
      assert.equal(meant.length, 1, `AGENTS.md marks ${folder}, which names ${meant.join(" and ") || "no AGENTS.md"}`);
    }
    assert.equal(marked.length, guides.length, "the layout block marks a folder twice");
  });

  it("first line names those above", () => {
    for (const guide of guides) {
      const first = read(guide).split(/\r?\n/)[0];
      for (const above of guidesAbove(guide, guides)) {
        assert.ok(first.includes(`\`${above}\``), `${guide}: its first line does not name ${above}`);
      }
      assert.ok(first.includes("the root `AGENTS.md`"), `${guide}: its first line does not name the root AGENTS.md`);
    }
  });

  it("named guides exist", () => {
    for (const guide of ["AGENTS.md", ...guides]) {
      for (const named of namedGuides(read(guide), guide)) {
        assert.ok(existsSync(join(ROOT, named)), `${guide} names ${named}, which does not exist`);
      }
    }
  });

  it("each stays small", () => {
    for (const guide of guides) {
      const chars = crlfLength(read(guide));
      assert.ok(chars < AREA_GUIDE_MAX_CHARS, `${guide} holds ${chars} characters, ${AREA_GUIDE_MAX_CHARS} at most`);
    }
  });
});
