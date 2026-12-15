// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Checks of the agent guides, run by CI with `node --test`: the root
// AGENTS.md, the AGENTS.md of each area next to its code and the
// path-scoped rules in .claude/rules that the root names. Claude Code
// reads AGENTS.md only while no CLAUDE.md or CLAUDE.local.md lies in the
// working folder or above it, loads a rules file whose frontmatter does not
// parse in every session, one whose globs match no file never, warns at
// start for a guide past its limit and cuts a file it loads later.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, posix, relative } from "node:path";
import { describe, it } from "node:test";

const ROOT = join(import.meta.dirname, "..");
const RULES = join(ROOT, ".claude", "rules");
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
// One glob a line, in double quotes, as the frontmatter of the rules has it.
const GLOB_LINE = /^ {2}- "([^"\\]+)"$/;
// Files that switch Claude Code from AGENTS.md to CLAUDE.md files.
const CLAUDE_FILES = new Set(["CLAUDE.md", "CLAUDE.local.md"]);

/** The rules files, as paths below RULES with forward slashes, none once the folder is gone. */
function rulesFiles() {
  if (!existsSync(RULES)) return [];
  return readdirSync(RULES, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".md"))
    .map((entry) => relative(RULES, join(entry.parentPath, entry.name)).replaceAll("\\", "/"))
    .sort();
}

/**
 * The globs of the `paths` list in the frontmatter of `text`. Throws for
 * any other form than the one the rules use: `---`, `paths:`, a glob a
 * line, `---`, so a file never loads in every session unnoticed.
 */
function pathsOf(text) {
  const lines = text.split(/\r?\n/);
  if (lines[0] !== "---" || lines[1] !== "paths:") {
    throw new Error('frontmatter starts with "---" and "paths:"');
  }
  const end = lines.indexOf("---", 2);
  if (end < 0) throw new Error('frontmatter ends with "---"');
  const globs = lines.slice(2, end).map((line) => {
    const glob = GLOB_LINE.exec(line)?.[1];
    if (!glob) throw new Error(`"${line}" is no glob in double quotes`);
    return glob;
  });
  if (globs.length === 0) throw new Error("paths holds no glob");
  return globs;
}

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

describe("path-scoped rules", () => {
  const files = rulesFiles();
  const read = (file) => readFileSync(join(RULES, file), "utf8");

  it("frontmatter parses with paths", () => {
    for (const file of files) {
      assert.doesNotThrow(() => pathsOf(read(file)), file);
    }
  });

  it("every glob matches a file", () => {
    const tracked = trackedFiles();
    for (const file of files) {
      for (const glob of pathsOf(read(file))) {
        assert.ok(
          tracked.some((path) => posix.matchesGlob(path, glob)),
          `${file}: "${glob}" matches no tracked file`,
        );
      }
    }
  });

  it("AGENTS.md names every rules file", () => {
    const guide = readFileSync(join(ROOT, "AGENTS.md"), "utf8");
    for (const file of files) {
      assert.ok(guide.includes(`\`${file}\``), `AGENTS.md does not name ${file}`);
    }
  });
});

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
      assert.ok(guides.some((guide) => marks(guide, folder)), `AGENTS.md marks ${folder}, which holds no AGENTS.md`);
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
