#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Makes the one APK for every phone that Google Play would make from an app
# bundle, with Google's bundletool, so a release starts its bundle in the
# emulator before it goes to Play. Only Play signs what it installs, so the
# APK carries a throwaway key and installs only where Vaultime is not
# installed yet. Takes java and keytool of JAVA_HOME, else of the PATH.
#
#   packaging/android/bundle-apk.sh <bundle.aab> <app.apk>
set -euo pipefail

# The bundletool release used, and the SHA-256 digest of its jar, which its
# release on GitHub names.
BUNDLETOOL_VERSION=1.18.3
BUNDLETOOL_SHA256=a099cfa1543f55593bc2ed16a70a7c67fe54b1747bb7301f37fdfd6d91028e29
# Days the throwaway key is valid, enough for one run.
THROWAWAY_KEY_DAYS=1

usage="usage: bundle-apk.sh <bundle.aab> <app.apk>"
bundle=${1:?$usage}
apk=${2:?$usage}
test -f "$bundle" || { echo "$bundle is not a file" >&2; exit 1; }

# The tool of the JDK named, from JAVA_HOME or the PATH.
jdk_tool() {
  local tool
  if [ -x "${JAVA_HOME:-}/bin/$1" ]; then
    tool="$JAVA_HOME/bin/$1"
  else
    tool=$(command -v "$1" || true)
  fi
  [ -x "$tool" ] || { echo "$1 not found, set JAVA_HOME" >&2; exit 1; }
  printf '%s' "$tool"
}
java=$(jdk_tool java)
keytool=$(jdk_tool keytool)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
jar="$work/bundletool.jar"
curl -fsSL --retry 3 -o "$jar" \
  "https://github.com/google/bundletool/releases/download/$BUNDLETOOL_VERSION/bundletool-all-$BUNDLETOOL_VERSION.jar"
echo "$BUNDLETOOL_SHA256  $jar" | sha256sum -c --quiet -

password=$(od -An -tx1 -N16 /dev/urandom | tr -d ' \n')
"$keytool" -genkeypair -keystore "$work/throwaway.p12" -storetype PKCS12 -storepass "$password" \
  -alias throwaway -keyalg RSA -keysize 2048 -validity "$THROWAWAY_KEY_DAYS" -dname CN=throwaway >/dev/null 2>&1
"$java" -jar "$jar" build-apks --bundle="$bundle" --output="$work/app.apks" --mode=universal \
  --ks="$work/throwaway.p12" --ks-pass="pass:$password" --ks-key-alias=throwaway
unzip -p "$work/app.apks" universal.apk > "$apk"
