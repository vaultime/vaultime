// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Writes the bash steps of the composite actions in .github/actions into a
// folder, one script each, for ShellCheck, as actionlint checks the steps
// of workflows only. Expressions become underscores of their length, as
// actionlint makes them, and each script's name gives its action and the
// line its step's run starts at.
//   node scripts/action-shells.mjs <folder>

import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const ACTIONS = join(import.meta.dirname, "..", ".github", "actions");
// What starts each script, as GitHub runs it with bash.
const HEADER = "# shellcheck shell=bash";
const EXPRESSION = /\$\{\{.*?\}\}/g;
const RUN = /^(\s*)(- )?run:\s*(.*)$/;
const SHELL = /^\s*(?:- )?shell:\s*(\S+)/;
const BLOCK = /^[|>][-+]?$/;

/** How far a line is indented, past every other for a blank one. */
function indentOf(line) {
  return line.trim() === "" ? Infinity : line.length - line.trimStart().length;
}

/** Whether a line starts a step of the list. */
function startsStep(line) {
  return line.trimStart().startsWith("- ");
}

/** The keys of the step whose run is at `at`, each of them at `indent`. */
function stepKeys(lines, at, indent) {
  let start = at;
  if (!startsStep(lines[at])) {
    while (start > 0 && indentOf(lines[start - 1]) >= indent) start--;
    if (start > 0 && indentOf(lines[start - 1]) === indent - 2 && startsStep(lines[start - 1])) start--;
  }
  let end = at + 1;
  while (end < lines.length && indentOf(lines[end]) >= indent) end++;
  return lines.slice(start, end).filter((line, index) => indentOf(line) === indent || (index === 0 && startsStep(line)));
}

/** The bash steps of an action's YAML, each with the line its run starts at. */
export function shellSteps(text) {
  const lines = text.split(/\r?\n/);
  const steps = [];
  for (let at = 0; at < lines.length; at++) {
    const run = RUN.exec(lines[at]);
    if (!run) continue;
    const indent = run[1].length + (run[2] ? 2 : 0);
    const shell = stepKeys(lines, at, indent)
      .map((line) => SHELL.exec(line)?.[1])
      .find(Boolean);
    if (shell !== "bash") continue;
    let script;
    if (BLOCK.test(run[3])) {
      const body = [];
      for (let next = at + 1; next < lines.length && indentOf(lines[next]) > indent; next++) body.push(lines[next]);
      while (body.length && body.at(-1).trim() === "") body.pop();
      const margin = Math.min(...body.map(indentOf));
      script = body.map((line) => line.slice(margin)).join("\n");
    } else {
      script = run[3].replace(/^'(.*)'$/, (_, inner) => inner.replaceAll("''", "'")).replace(/^"(.*)"$/, "$1");
    }
    steps.push({ line: at + 1, script: script.replace(EXPRESSION, (expression) => "_".repeat(expression.length)) });
  }
  return steps;
}

/** Writes each bash step of the actions below `actions` into `folder`, and the paths written. */
export function writeSteps(folder, actions = ACTIONS) {
  mkdirSync(folder, { recursive: true });
  const written = [];
  for (const action of readdirSync(actions).sort()) {
    const text = readFileSync(join(actions, action, "action.yml"), "utf8");
    for (const { line, script } of shellSteps(text)) {
      const path = join(folder, `${action}.${line}.sh`);
      writeFileSync(path, `${HEADER}\n${script}\n`);
      written.push(path);
    }
  }
  return written;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const folder = process.argv[2];
  if (!folder) {
    console.error("usage: node scripts/action-shells.mjs <folder>");
    process.exit(1);
  }
  console.log(`${writeSteps(folder).length} bash steps of the actions written to ${folder}`);
}
