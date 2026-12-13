// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Tests of check-update-signature.mjs, run by CI with `node --test`. The
// keys and the signature are throwaway ones that `tauri signer generate`
// and `tauri signer sign --app-version 0.8.0` made, whose secret halves
// are gone.

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";

import { checkSignature, readPublicKey } from "./check-update-signature.mjs";

// Key 7C94F57E22A88E96, which made SIGNATURE.
const SIGNING_KEY =
  "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDdDOTRGNTdFMjJBODhFOTYKUldTV2pxZ2lmdldVZkZKdFNXYW5NMm1ZeXFqaXUvUDR1MXZncklDOHFWTjBFZlNyR1phcDFneEIK";
// Key DCF88CEFB5A5A774, which signed nothing here.
const OTHER_KEY =
  "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IERDRjg4Q0VGQjVBNUE3NzQKUldSMHA2VzE3NHo0M1BIaW5rOVNZQjZTZnN4bnRONkoyTUgwN2NZWGRZNGR1QkdEZFJ5SmEzbnEK";
const NAME = "Vaultime_0.8.0_x64-setup.exe";
const CONTENT = "A throwaway installer for the signature test.\n";
const SIGNATURE =
  "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTV2pxZ2lmdldVZkJydUpUWiswTnFXVEJlbmI1Rm9SZ2NzVUNGQ0c5eVhUSzRLVmhHa3FBYVQySlRscUd3dnBXOExDbXN2eDF4UzY1N2ErSU42U2gwMzd3c3NraFpycHc4PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3MTAwNjA0CWZpbGU6VmF1bHRpbWVfMC44LjBfeDY0LXNldHVwLmV4ZQl2ZXJzaW9uOjAuOC4wCnpLQ3FmS3Z5Wkc4S1h5SWtTVGw1UFJGM2lSaG5zdThOd3FCcGtYVERUR1BJZE81ek96ZklIUTd6ekx2dytkdUhHaFZvY2pJS0xKMFFlMFoyaVB0aENRPT0K";

const folder = mkdtempSync(join(tmpdir(), "vaultime-signature-"));
after(() => rmSync(folder, { recursive: true, force: true }));

/** A file named `name` that holds `content`. */
function file(content, name = NAME) {
  const path = join(folder, name);
  writeFileSync(path, content);
  return path;
}

/** SIGNATURE with its lines as `change` leaves them. */
function changed(change) {
  const lines = Buffer.from(SIGNATURE, "base64").toString("utf8").split("\n");
  return Buffer.from(change(lines).join("\n")).toString("base64");
}

describe("the updater signature check", () => {
  it("passes the signing key", async () => {
    await checkSignature(readPublicKey(SIGNING_KEY), "0.8.0", file(CONTENT), SIGNATURE);
  });

  it("refuses another key", async () => {
    await assert.rejects(
      checkSignature(readPublicKey(OTHER_KEY), "0.8.0", file(CONTENT), SIGNATURE),
      /signed with the key 7C94F57E22A88E96, not with DCF88CEFB5A5A774/,
    );
  });

  it("refuses a changed file", async () => {
    await assert.rejects(
      checkSignature(readPublicKey(SIGNING_KEY), "0.8.0", file(`${CONTENT}more`), SIGNATURE),
      /does not sign Vaultime_0\.8\.0_x64-setup\.exe as it is/,
    );
  });

  it("refuses a changed comment", async () => {
    const later = changed((lines) => [lines[0], lines[1], lines[2].replace("version:0.8.0", "version:0.9.0"), lines[3]]);
    await assert.rejects(
      checkSignature(readPublicKey(SIGNING_KEY), "0.9.0", file(CONTENT), later),
      /trusted comment of .* was changed/,
    );
  });

  it("refuses another version or file", async () => {
    await assert.rejects(
      checkSignature(readPublicKey(SIGNING_KEY), "0.8.1", file(CONTENT), SIGNATURE),
      /signs Vaultime_0\.8\.0_x64-setup\.exe 0\.8\.0, not Vaultime_0\.8\.0_x64-setup\.exe 0\.8\.1/,
    );
    await assert.rejects(
      checkSignature(readPublicKey(SIGNING_KEY), "0.8.0", file(CONTENT, "Vaultime_0.8.0_x64.msi"), SIGNATURE),
      /not Vaultime_0\.8\.0_x64\.msi 0\.8\.0/,
    );
  });

  it("refuses an unhashed signature", async () => {
    // A signature of the file itself, not of its hash.
    // Minisign's legacy kind, named "Ed" where a hash's is "ED".
    const legacy = changed((lines) => {
      const signed = Buffer.from(lines[1], "base64");
      signed.write("Ed", 0, "latin1");
      return [lines[0], signed.toString("base64"), ...lines.slice(2)];
    });
    await assert.rejects(
      checkSignature(readPublicKey(SIGNING_KEY), "0.8.0", file(CONTENT), legacy),
      /does not sign the hash of the file/,
    );
  });

  it("reads the key of tauri.conf.json", () => {
    const config = JSON.parse(readFileSync(new URL("../apps/desktop/src-tauri/tauri.conf.json", import.meta.url), "utf8"));
    const { id } = readPublicKey(config.plugins.updater.pubkey);
    // Installed apps check every update with this key, so it never changes.
    assert.equal(Buffer.from(id).reverse().toString("hex").toUpperCase(), "25616400715AF1D6");
  });
});
