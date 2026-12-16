// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Tests of cargo-test-report.mjs, run by CI with `node --test`.

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { annotation, failures } from "./cargo-test-report.mjs";

// The end of a failed run of cargo test on Windows, as libtest prints it.
const OUTPUT = [
  "test backup::taken::tests::kept ... ok",
  "test backup::taken::tests::taken_stays ... FAILED",
  "",
  "failures:",
  "",
  "---- backup::taken::tests::taken_stays stdout ----",
  "",
  "thread 'backup::taken::tests::taken_stays' (5664) panicked at src\\backup\\taken.rs:291:51:",
  "called `Result::unwrap()` on an `Err` value: Os { code: 5, kind: PermissionDenied }",
  "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
  "",
  "---- db::tests::counts stdout ----",
  "thread 'db::tests::counts' panicked at src/db/mod.rs:12:5:",
  "assertion `left == right` failed",
  "  left: 1",
  " right: 2",
  "",
  "failures:",
  "    backup::taken::tests::taken_stays",
  "    db::tests::counts",
  "",
  "test result: FAILED. 1 passed; 2 failed; 0 ignored",
].join("\r\n");

describe("cargo-test-report", () => {
  it("finds each failed test", () => {
    assert.deepEqual(failures(OUTPUT), [
      {
        test: "backup::taken::tests::taken_stays",
        file: "src/backup/taken.rs",
        line: 291,
        message: "called `Result::unwrap()` on an `Err` value: Os { code: 5, kind: PermissionDenied }",
      },
      {
        test: "db::tests::counts",
        file: "src/db/mod.rs",
        line: 12,
        message: "assertion `left == right` failed\n  left: 1\n right: 2",
      },
    ]);
  });

  it("finds nothing when tests pass", () => {
    assert.deepEqual(failures("test a ... ok\n\ntest result: ok. 1 passed"), []);
  });

  it("annotates the panicking line", () => {
    const [, failure] = failures(OUTPUT);
    assert.equal(
      annotation("apps/api", failure, () => true),
      "::error file=apps/api/src/db/mod.rs,line=12,title=db%3A%3Atests%3A%3Acounts::assertion `left == right` failed%0A  left: 1%0A right: 2",
    );
  });

  it("skips files the crate lacks", () => {
    const [failure] = failures(OUTPUT);
    assert.ok(annotation("apps/api", failure, () => false).startsWith("::error title="));
  });
});
