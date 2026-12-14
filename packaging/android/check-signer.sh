#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Checks that the signature of every APK or app bundle named verifies and
# that the release certificate pinned in release-certificate-sha256.txt
# beside this script made it, and no other. A phone installs an update only
# over an app signed by the same key, so an APK of another key must never go
# out, and Google Play takes a bundle only from the key it holds for the
# app. APKs take the apksigner of the Android SDK: APKSIGNER, else the one on
# the PATH, else the one of the newest build tools in ANDROID_HOME. Bundles,
# which carry a JAR signature, take jarsigner and keytool: JARSIGNER and
# KEYTOOL, else those of JAVA_HOME, else those on the PATH.
#
#   packaging/android/check-signer.sh <apk or aab> ...
set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "usage: check-signer.sh <apk or aab> ..." >&2
  exit 1
fi

pin_file="$(cd "$(dirname "$0")" && pwd)/release-certificate-sha256.txt"
# The digest as keytool or apksigner print it, without the comments.
pinned=$(sed -e 's/#.*//' "$pin_file" | tr -d ' :\r\n' | tr 'A-F' 'a-f')
if ! [[ $pinned =~ ^[0-9a-f]{64}$ ]]; then
  echo "No release certificate is pinned in $pin_file, so nothing passes." >&2
  echo "Write the SHA-256 digest of the release key's certificate there, as its comments say." >&2
  exit 1
fi

# The tool of the JDK named, by its variable, JAVA_HOME or the PATH.
jdk_tool() {
  local name=$1 variable=$2
  local tool=${!variable:-}
  if [ -z "$tool" ] && [ -x "${JAVA_HOME:-}/bin/$name" ]; then
    tool="$JAVA_HOME/bin/$name"
  fi
  tool=${tool:-$(command -v "$name" || true)}
  if [ ! -x "$tool" ]; then
    echo "$name not found, set $variable or JAVA_HOME" >&2
    exit 1
  fi
  printf '%s' "$tool"
}

apksigner=""
find_apksigner() {
  [ -z "$apksigner" ] || return 0
  apksigner=${APKSIGNER:-$(command -v apksigner || true)}
  if [ -z "$apksigner" ] && [ -d "${ANDROID_HOME:-}/build-tools" ]; then
    apksigner=$(find "$ANDROID_HOME/build-tools" -mindepth 2 -maxdepth 2 -name apksigner | sort -V | tail -n 1)
  fi
  if [ ! -x "$apksigner" ]; then
    echo "apksigner not found, set APKSIGNER or ANDROID_HOME" >&2
    exit 1
  fi
}

for file in "$@"; do
  case "$file" in
    *.aab)
      jarsigner=$(jdk_tool jarsigner JARSIGNER)
      keytool=$(jdk_tool keytool KEYTOOL)
      # Without -strict, as the release key's certificate signs itself,
      # which jarsigner warns of. An entry left unsigned fails all the same.
      # In English, which the checks read, whatever the system's language,
      # and without the carriage return the JDK on Windows ends lines with.
      english=(-J-Duser.language=en -J-Duser.country=US)
      if ! verified=$("$jarsigner" "${english[@]}" -verify "$file" | tr -d '\r') ||
        ! grep -qx "jar verified." <<<"$verified" ||
        grep -qi "unsigned entries" <<<"$verified"; then
        echo "$file: its signature does not verify" >&2
        printf '%s\n' "$verified" >&2
        exit 1
      fi
      certificates=$("$keytool" "${english[@]}" -printcert -jarfile "$file" | tr -d '\r')
      # Every certificate of every signer, so a second key differs too.
      signers=$(sed -nE 's/^[[:space:]]*SHA256: ([0-9A-Fa-f:]+)[[:space:]]*$/\1/p' <<<"$certificates" |
        tr -d ':' | tr 'A-F' 'a-f' | sort -u)
      names=$(sed -nE 's/^Owner: //p' <<<"$certificates" | sort -u | paste -sd ';' -)
      ;;
    *)
      find_apksigner
      if ! certificates=$("$apksigner" verify --print-certs "$file"); then
        echo "$file: its signature does not verify" >&2
        exit 1
      fi
      # The certificate of every signer of every scheme, as "V2 Signer:" or
      # "Signer #1" by the version of apksigner, so a second key differs too.
      signers=$(sed -nE 's/^(V[0-9.]+ )?Signer( #[0-9]+)?:? certificate SHA-256 digest: ([0-9a-fA-F]+)$/\3/p' <<<"$certificates" |
        tr 'A-F' 'a-f' | sort -u)
      names=$(sed -nE 's/^(V[0-9.]+ )?Signer( #[0-9]+)?:? certificate DN: //p' <<<"$certificates" | sort -u | paste -sd ';' -)
      ;;
  esac
  if [ "$signers" != "$pinned" ]; then
    echo "$file is signed by ${names:-no certificate} (${signers//$'\n'/, }), not by the release certificate $pinned" >&2
    exit 1
  fi
  echo "$file: signed by the release certificate"
done
