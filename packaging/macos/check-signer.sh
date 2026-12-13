#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Checks that each Mac app named, as a disk image, an app or the updater's
# archive of one, is signed as a whole by the certificate pinned in
# release-certificate-sha256.txt beside this script and no other, and that
# its designated requirement names that certificate rather than the code's
# hash, so macOS takes each new version for the same app. An app signed by
# another certificate must never go out, as macOS would take it for another
# app. A disk image carries the signature too. Every app named has to be the
# same build, so an update installs what the disk image holds. Runs on a
# Mac.
#
#   packaging/macos/check-signer.sh [--pin <file>] <dmg | app | app.tar.gz> ...
#
# --pin reads the digest from another file, as the release workflow does for
# the throwaway certificate of a manual run.
set -euo pipefail
shopt -s nullglob

usage="usage: check-signer.sh [--pin <file>] <dmg | app | app.tar.gz> ..."
pin_file="$(cd "$(dirname "$0")" && pwd)/release-certificate-sha256.txt"
if [ "${1:-}" = --pin ]; then
  pin_file=${2:?$usage}
  shift 2
fi
if [ "$#" -eq 0 ]; then
  echo "$usage" >&2
  exit 1
fi

# The digest as openssl or shasum print it, without the comments.
pinned=$(sed -e 's/#.*//' "$pin_file" | tr -d ' :\r\n' | tr 'A-F' 'a-f')
if ! [[ $pinned =~ ^[0-9a-f]{64}$ ]]; then
  echo "No certificate is pinned in $pin_file, so no Mac app passes." >&2
  echo "Write the SHA-256 digest of the signing certificate there, as its comments say." >&2
  exit 1
fi

work=$(mktemp -d)
mounts=()
cleanup() {
  for mount in ${mounts[@]+"${mounts[@]}"}; do
    hdiutil detach -quiet "$mount" || true
  done
  rm -rf "$work"
}
trap cleanup EXIT

# The SHA-1 hash of the certificate that signed `code`, which a designated
# requirement names, once that certificate is the pinned one and the only
# one, as a certificate of Vaultime's own has none above it.
signer_of() {
  local code=$1 prefix certificates digest name
  prefix=$(mktemp "$work/certificate.XXXXXX")
  if ! codesign -d --extract-certificates="$prefix-" "$code" 2>/dev/null; then
    echo "$code is not signed" >&2
    return 1
  fi
  certificates=("$prefix"-*)
  if [ "${#certificates[@]}" -ne 1 ]; then
    echo "$code carries ${#certificates[@]} certificates, not the one of Vaultime's own" >&2
    return 1
  fi
  digest=$(shasum -a 256 "${certificates[0]}" | cut -d ' ' -f 1)
  if [ "$digest" != "$pinned" ]; then
    name=$(codesign -dvv "$code" 2>&1 | sed -n 's/^Authority=//p' | head -n 1)
    echo "$code is signed by ${name:-no named certificate} ($digest), not by the pinned certificate $pinned" >&2
    return 1
  fi
  shasum -a 1 "${certificates[0]}" | cut -d ' ' -f 1
}

builds=()
check_app() {
  local app=$1 identifier leaf requirement program build
  if ! codesign --verify --deep --strict "$app"; then
    echo "$app: its signature does not verify" >&2
    return 1
  fi
  identifier=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Contents/Info.plist")
  leaf=$(signer_of "$app")
  requirement=$(codesign -d -r- "$app" 2>&1 | sed -n 's/^designated => //p')
  if [ "$requirement" != "identifier \"$identifier\" and certificate leaf = H\"$leaf\"" ]; then
    echo "$app: its designated requirement is \"$requirement\", not the identifier and the certificate" >&2
    return 1
  fi
  for program in "$app/Contents/MacOS/"*; do
    signer_of "$program" >/dev/null
  done
  build=$(codesign -dvvv "$app" 2>&1 | sed -n 's/^CDHash=//p')
  builds+=("$build")
  echo "$app: signed by the pinned certificate, build $build"
  codesign -dvv "$app" 2>&1 | grep -E '^(Identifier|Authority|TeamIdentifier|CodeDirectory)' | sed -e 's/^/  /'
}

for path in "$@"; do
  case "$path" in
    *.dmg)
      if ! codesign --verify --strict "$path"; then
        echo "$path: its signature does not verify" >&2
        exit 1
      fi
      signer_of "$path" >/dev/null
      echo "$path: signed by the pinned certificate"
      mount=$(mktemp -d "$work/mount.XXXXXX")
      hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$path" >/dev/null
      mounts+=("$mount")
      apps=("$mount"/*.app)
      ;;
    *.app.tar.gz)
      unpacked=$(mktemp -d "$work/archive.XXXXXX")
      tar -xzf "$path" -C "$unpacked"
      apps=("$unpacked"/*.app)
      ;;
    *.app)
      apps=("$path")
      ;;
    *)
      echo "$path is no disk image, app or updater archive" >&2
      exit 1
      ;;
  esac
  if [ "${#apps[@]}" -ne 1 ]; then
    echo "$path holds ${#apps[@]} apps, not one" >&2
    exit 1
  fi
  check_app "${apps[0]}"
done

if [ "$(printf '%s\n' "${builds[@]}" | sort -u | grep -c .)" -ne 1 ]; then
  echo "The apps named are different builds: ${builds[*]}" >&2
  exit 1
fi
