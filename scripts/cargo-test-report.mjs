// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Names the tests that failed in the output of cargo test, for CI: an
// annotation at the line where each one panicked, which GitHub shows on the
// change, and a list in the job's summary.
//   node scripts/cargo-test-report.mjs <crate folder> <output of cargo test>
// The crate folder, like apps/api, is where cargo ran, as the panics name
// their files from there.

import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// The line libtest starts a failed test's output with, and the panic in it.
const OUTPUT_START = /^---- (\S+) stdout ----$/;
const PANIC = /^thread '([^']+)'(?: \(\d+\))? panicked at (.+?):(\d+):(\d+):$/;
// The lines of a panic's message an annotation shows.
const MESSAGE_MAX_LINES = 6;

/** Each failed test with where it panicked and the start of its message. */
export function failures(output) {
  const lines = output.replace(/\r\n/g, "\n").split("\n");
  const found = [];
  let test = null;
  for (let index = 0; index < lines.length; index++) {
    const start = OUTPUT_START.exec(lines[index]);
    if (start) {
      test = start[1];
      continue;
    }
    const panic = PANIC.exec(lines[index]);
    if (panic && test) {
      const message = [];
      for (let next = index + 1; next < lines.length && message.length < MESSAGE_MAX_LINES; next++) {
        if (lines[next] === "" || lines[next].startsWith("note: ")) break;
        message.push(lines[next]);
      }
      found.push({ test, file: panic[2].replace(/\\/g, "/"), line: Number(panic[3]), message: message.join("\n") });
      test = null;
    }
  }
  return found;
}

/** A workflow command's message, with what GitHub reads as markup escaped. */
function escapeData(text) {
  return text.replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
}

/** A workflow command's property, escaped as its message and for its separators. */
function escapeProperty(text) {
  return escapeData(text).replace(/:/g, "%3A").replace(/,/g, "%2C");
}

/** The annotation of one failure, at its file when the crate has it. */
export function annotation(crate, failure, exists = existsSync) {
  const path = `${crate}/${failure.file}`;
  const where = exists(path) ? `file=${escapeProperty(path)},line=${failure.line},` : "";
  return `::error ${where}title=${escapeProperty(failure.test)}::${escapeData(failure.message || "panicked")}`;
}

function main([crate, log]) {
  if (!crate || !log) {
    console.error("usage: cargo-test-report.mjs <crate folder> <output of cargo test>");
    process.exit(1);
  }
  const found = failures(readFileSync(log, "utf8"));
  for (const failure of found) console.log(annotation(crate, failure));
  if (process.env.GITHUB_STEP_SUMMARY && found.length > 0) {
    const rows = found.map((failure) => `| \`${failure.test}\` | \`${crate}/${failure.file}:${failure.line}\` |`);
    const summary = [`### Failed tests in ${crate}`, "", "| Test | Panicked at |", "| --- | --- |", ...rows, ""];
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary.join("\n")}\n`);
  }
  if (found.length === 0) console.log("no failed test named a panic, the log above says what failed");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2));
}
