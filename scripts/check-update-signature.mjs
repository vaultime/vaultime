// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Checks the updater signature of each file named against the public key
// that installed apps hold, the one in tauri.conf.json, and that its trusted
// comment names that file and version. A signature made with another key
// would publish an update that every app finds and then refuses to install,
// so publish-downloads.sh runs this before it uploads anything.
//   node scripts/check-update-signature.mjs <tauri.conf.json> <version> <file> ...
// The signature of each file is <file>.sig beside it, a minisign signature
// in base64 as `tauri signer` writes it.

import { createHash, createPublicKey, verify } from "node:crypto";
import { createReadStream, readFileSync } from "node:fs";
import { basename } from "node:path";
import { pathToFileURL } from "node:url";

// Minisign's names for an Ed25519 key and for a signature of the file's
// BLAKE2b-512 hash, the one kind `tauri signer` makes. Any other kind stops
// the release too.
const ED25519_KEY = "Ed";
const PREHASHED = "ED";
// Lengths in minisign's format: the algorithm, the key id, an Ed25519 key
// and an Ed25519 signature.
const ALGORITHM_BYTES = 2;
const KEY_ID_BYTES = 8;
const KEY_BYTES = 32;
const SIGNATURE_BYTES = 64;
const TRUSTED_PREFIX = "trusted comment: ";

/** The lines of a minisign file that comes in base64, as Tauri keeps both keys and signatures. */
function minisignLines(base64, what) {
  const lines = Buffer.from(base64.trim(), "base64").toString("utf8").split(/\r?\n/);
  if (lines.length < 2) throw new Error(`${what} is not a minisign file`);
  return lines;
}

/** The public key of `pubkey` from tauri.conf.json, with the key id a signature names. */
export function readPublicKey(pubkey) {
  const bytes = Buffer.from(minisignLines(pubkey, "the public key")[1], "base64");
  if (
    bytes.length !== ALGORITHM_BYTES + KEY_ID_BYTES + KEY_BYTES ||
    bytes.subarray(0, ALGORITHM_BYTES).toString("latin1") !== ED25519_KEY
  ) {
    throw new Error("the public key is not an Ed25519 key of minisign");
  }
  const id = bytes.subarray(ALGORITHM_BYTES, ALGORITHM_BYTES + KEY_ID_BYTES);
  const x = bytes.subarray(ALGORITHM_BYTES + KEY_ID_BYTES);
  return {
    id,
    key: createPublicKey({ key: { kty: "OKP", crv: "Ed25519", x: x.toString("base64url") }, format: "jwk" }),
  };
}

/** Minisign prints a key id as hex of its bytes in reverse. */
function idText(id) {
  return Buffer.from(id).reverse().toString("hex").toUpperCase();
}

/** The BLAKE2b-512 hash of the file at `path`, read in pieces as installers are large. */
async function fileHash(path) {
  const hash = createHash("blake2b512");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest();
}

/**
 * Throws unless `signature`, the text of a .sig file, signs the file at
 * `path` with `publicKey` and its trusted comment names the file's name and
 * `version`. The comment counts only once its own signature checked out.
 */
export async function checkSignature(publicKey, version, path, signature) {
  const name = basename(path);
  const lines = minisignLines(signature, `${name}.sig`);
  const signed = Buffer.from(lines[1], "base64");
  const trusted = lines[2] ?? "";
  const global = Buffer.from(lines[3] ?? "", "base64");
  if (signed.length !== ALGORITHM_BYTES + KEY_ID_BYTES + SIGNATURE_BYTES || global.length !== SIGNATURE_BYTES) {
    throw new Error(`${name}.sig is not an Ed25519 signature of minisign`);
  }
  if (!trusted.startsWith(TRUSTED_PREFIX)) throw new Error(`${name}.sig has no trusted comment`);
  if (signed.subarray(0, ALGORITHM_BYTES).toString("latin1") !== PREHASHED) {
    throw new Error(`${name}.sig does not sign the hash of the file, as tauri signer does`);
  }
  const id = signed.subarray(ALGORITHM_BYTES, ALGORITHM_BYTES + KEY_ID_BYTES);
  if (!id.equals(publicKey.id)) {
    throw new Error(
      `${name}.sig is signed with the key ${idText(id)}, not with ${idText(publicKey.id)} of tauri.conf.json, which installed apps hold`,
    );
  }
  const bytes = signed.subarray(ALGORITHM_BYTES + KEY_ID_BYTES);
  if (!verify(null, await fileHash(path), publicKey.key, bytes)) {
    throw new Error(`${name}.sig does not sign ${name} as it is`);
  }
  const comment = trusted.slice(TRUSTED_PREFIX.length);
  if (!verify(null, Buffer.concat([bytes, Buffer.from(comment, "utf8")]), publicKey.key, global)) {
    throw new Error(`the trusted comment of ${name}.sig was changed after it was signed`);
  }
  const fields = new Map(comment.split("\t").map((field) => [field.split(":", 1)[0], field.slice(field.indexOf(":") + 1)]));
  if (fields.get("file") !== name || fields.get("version") !== version) {
    throw new Error(`${name}.sig signs ${fields.get("file") ?? "no file"} ${fields.get("version") ?? "of no version"}, not ${name} ${version}`);
  }
}

async function main() {
  const [config, version, ...files] = process.argv.slice(2);
  if (!config || !version || files.length === 0) {
    console.error("usage: check-update-signature.mjs <tauri.conf.json> <version> <file> ...");
    process.exit(1);
  }
  const publicKey = readPublicKey(JSON.parse(readFileSync(config, "utf8")).plugins.updater.pubkey);
  for (const file of files) {
    await checkSignature(publicKey, version, file, readFileSync(`${file}.sig`, "utf8"));
    console.log(`${basename(file)}: signed with the updater key ${idText(publicKey.id)}`);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
