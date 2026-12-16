// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Tests of action-shells.mjs, run by CI with `node --test`.

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";

import { shellSteps, writeSteps } from "./action-shells.mjs";

const ACTION = `runs:
  using: composite
  steps:
    - name: Block
      shell: bash
      env:
        WHAT: \${{ inputs.what }}
      run: |
        echo "$WHAT"

        echo done
    - run: echo one line
      shell: bash
    - name: Not bash
      shell: pwsh
      run: Write-Output here
    - uses: actions/cache@v5
      with:
        path: x
    - shell: bash
      run: echo "\${{ inputs.inline }}"
`;

describe("action-shells", () => {
  const folder = mkdtempSync(join(tmpdir(), "vaultime-action-shells-"));
  after(() => rmSync(folder, { recursive: true, force: true }));

  it("finds the bash steps", () => {
    assert.deepEqual(
      shellSteps(ACTION).map((step) => step.line),
      [8, 12, 21],
    );
  });

  it("keeps a block's lines", () => {
    assert.equal(shellSteps(ACTION)[0].script, 'echo "$WHAT"\n\necho done');
  });

  it("blanks out expressions", () => {
    const inline = shellSteps(ACTION)[2].script;
    assert.equal(inline, `echo "${"_".repeat("${{ inputs.inline }}".length)}"`);
  });

  it("writes the real actions' steps", () => {
    const written = writeSteps(folder);
    assert.ok(written.some((path) => path.includes("android-build.")));
    assert.ok(written.every((path) => readFileSync(path, "utf8").startsWith("# shellcheck shell=bash\n")));
  });
});
