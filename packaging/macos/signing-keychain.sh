#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Puts the signing certificate of a PKCS#12 file into a keychain of its own,
# which codesign finds in the user's list and opens without asking, and
# prints the SHA-1 hash that names the certificate to codesign and to Tauri's
# APPLE_SIGNING_IDENTITY. Tauri's own import takes only certificates Apple
# issued. macOS does not trust a certificate of Vaultime's own, which codesign
# signs with all the same. Meant for a CI runner, as it changes the user's
# list of keychains. `security delete-keychain` takes it off again. A local
# build, which runs without it, stays signed ad hoc.
#
#   CERTIFICATE_PASSWORD=... signing-keychain.sh <p12> <new keychain>
set -euo pipefail

p12=${1:?usage: signing-keychain.sh <p12> <new keychain>}
keychain=${2:?usage: signing-keychain.sh <p12> <new keychain>}
: "${CERTIFICATE_PASSWORD:?the password of the p12 file}"
# Locks the keychain again after six hours, longer than any build.
lock_after_secs=21600

keychain_password=$(openssl rand -hex 32)
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -lut "$lock_after_secs" "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$p12" -k "$keychain" -f pkcs12 -P "$CERTIFICATE_PASSWORD" -T /usr/bin/codesign >/dev/null
# Lets codesign use the key without a prompt.
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_password" "$keychain" >/dev/null

keychains=("$keychain")
while IFS= read -r line; do
  line=${line#"${line%%[![:space:]]*}"}
  line=${line#\"}
  keychains+=("${line%\"}")
done < <(security list-keychains -d user)
security list-keychains -d user -s "${keychains[@]}"

# Listed as not trusted, which codesign does not ask for.
identities=$(security find-identity -p codesigning "$keychain" |
  sed -nE 's/^ *[0-9]+\) ([0-9A-F]{40}) .*/\1/p' | sort -u)
if [ "$(grep -c . <<<"$identities")" -ne 1 ]; then
  echo "Expected one signing identity in $p12, found ${identities:-none}." >&2
  exit 1
fi
echo "$identities"
