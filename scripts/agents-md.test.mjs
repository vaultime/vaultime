// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Checks of the agent guides, run by CI with `node --test`: the root
// AGENTS.md and the path-scoped rules in .claude/rules that it names.
// Claude Code reads AGENTS.md only while no CLAUDE.md or CLAUDE.local.md
// lies in the working folder or above it, loads a rules file whose
// frontmatter does not parse in every session, one whose globs match no
// file never, and warns at start for a guide past its limit.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { join, posix, relative } from "node:path";
import { describe, it } from "node:test";

const ROOT = join(import.meta.dirname, "..");
const RULES = join(ROOT, ".claude", "rules");
// Where Claude Code starts to warn for a file it loads at every start.
const ROOT_GUIDE_MAX_CHARS = 40_000;
// One glob a line, in double quotes, as the frontmatter of the rules has it.
const GLOB_LINE = /^ {2}- "([^"\\]+)"$/;
// Files that switch Claude Code from AGENTS.md to CLAUDE.md files.
const CLAUDE_FILES = new Set(["CLAUDE.md", "CLAUDE.local.md"]);

/** The rules files, as paths below RULES with forward slashes. */
function rulesFiles() {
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

describe("path-scoped rules", () => {
  const files = rulesFiles();
  const read = (file) => readFileSync(join(RULES, file), "utf8");

  it("finds the rules files", () => {
    assert.ok(files.length > 0, "no file in .claude/rules");
  });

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
    const chars = crlfLength(readFileSync(join(ROOT, "AGENTS.md"), "utf8"));
    assert.ok(chars < ROOT_GUIDE_MAX_CHARS, `AGENTS.md holds ${chars} characters, ${ROOT_GUIDE_MAX_CHARS} at most`);
  });

  it("no tracked CLAUDE.md", () => {
    const found = trackedFiles().filter((path) => CLAUDE_FILES.has(posix.basename(path)));
    assert.deepEqual(found, [], "a CLAUDE.md or CLAUDE.local.md turns off every AGENTS.md in Claude Code");
  });
});
