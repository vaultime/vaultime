#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Checks that the signature of every APK named verifies and that the release
# certificate pinned in release-certificate-sha256.txt beside this script
# made it, and no other. A phone installs an update only over an app signed
# by the same key, so an APK of another key must never go out. Takes the
# apksigner of the Android SDK: APKSIGNER, else the one on the PATH, else the
# one of the newest build tools in ANDROID_HOME.
#
#   packaging/android/check-signer.sh <apk> ...
set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "usage: check-signer.sh <apk> ..." >&2
  exit 1
fi

pin_file="$(cd "$(dirname "$0")" && pwd)/release-certificate-sha256.txt"
# The digest as keytool or apksigner print it, without the comments.
pinned=$(sed -e 's/#.*//' "$pin_file" | tr -d ' :\r\n' | tr 'A-F' 'a-f')
if ! [[ $pinned =~ ^[0-9a-f]{64}$ ]]; then
  echo "No release certificate is pinned in $pin_file, so no APK passes." >&2
  echo "Write the SHA-256 digest of the release key's certificate there, as its comments say." >&2
  exit 1
fi

apksigner=${APKSIGNER:-$(command -v apksigner || true)}
if [ -z "$apksigner" ] && [ -d "${ANDROID_HOME:-}/build-tools" ]; then
  apksigner=$(find "$ANDROID_HOME/build-tools" -mindepth 2 -maxdepth 2 -name apksigner | sort -V | tail -n 1)
fi
if [ ! -x "$apksigner" ]; then
  echo "apksigner not found, set APKSIGNER or ANDROID_HOME" >&2
  exit 1
fi

for apk in "$@"; do
  if ! certificates=$("$apksigner" verify --print-certs "$apk"); then
    echo "$apk: its signature does not verify" >&2
    exit 1
  fi
  # The certificate of every signer of every scheme, as "V2 Signer:" or
  # "Signer #1" by the version of apksigner, so a second key differs too.
  signers=$(sed -nE 's/^(V[0-9.]+ )?Signer( #[0-9]+)?:? certificate SHA-256 digest: ([0-9a-fA-F]+)$/\3/p' <<<"$certificates" |
    tr 'A-F' 'a-f' | sort -u)
  if [ "$signers" != "$pinned" ]; then
    names=$(sed -nE 's/^(V[0-9.]+ )?Signer( #[0-9]+)?:? certificate DN: //p' <<<"$certificates" | sort -u | paste -sd ';' -)
    echo "$apk is signed by ${names:-no certificate} (${signers//$'\n'/, }), not by the release certificate $pinned" >&2
    exit 1
  fi
  echo "$apk: signed by the release certificate"
done
