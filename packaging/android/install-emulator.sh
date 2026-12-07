#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs the newest Android Emulator and the system image the smoke test
# starts with the SDK manager of ANDROID_HOME, as CI does before the
# emulator action, whose own install then finds nothing to do. A download
# that broke off leaves an archive the SDK manager cannot open, so a failed
# try removes the partial download and a package that is not complete before
# the next one, and says what failed. Prints the revisions of both packages,
# the key of the cache that keeps them.
#
#   packaging/android/install-emulator.sh <api level> <target> <arch>
set -euo pipefail

usage="usage: install-emulator.sh <api level> <target> <arch>"
api=${1:?$usage}
target=${2:?$usage}
arch=${3:?$usage}
# How often to try each package, and the pause after the first failed try,
# which doubles after each, in seconds.
install_tries=3
retry_pause=15

sdk=${ANDROID_HOME:?ANDROID_HOME is not set}
sdkmanager="$sdk/cmdline-tools/latest/bin/sdkmanager"
emulator_dir="$sdk/emulator"
image="system-images;android-$api;$target;$arch"
image_dir="$sdk/system-images/android-$api/$target/$arch"
log=$(mktemp)
trap 'rm -f "$log"' EXIT

# What the folder of the emulator or of the image lacks for a start, or
# nothing. The SDK manager moves a package into place with its package.xml
# only once its archive unpacked whole.
missing() {
  local file version code=0
  case $1 in
    emulator)
      for file in package.xml source.properties emulator; do
        [ -s "$emulator_dir/$file" ] || { echo "$emulator_dir/$file is missing"; return; }
      done
      # With -no-window, as the emulator action starts it, the launcher runs
      # the headless qemu. Plain -version runs the windowed one, which needs
      # desktop libraries a runner may lack and CI never loads.
      version=$("$emulator_dir/emulator" -no-window -version 2>&1) || code=$?
      if [ "$code" -ne 0 ]; then
        echo "emulator -no-window -version ended with $code: $(grep -m 1 . <<<"$version")"
      fi
      ;;
    image)
      for file in package.xml source.properties system.img kernel-ranchu; do
        [ -s "$image_dir/$file" ] || { echo "$image_dir/$file is missing"; return; }
      done
      ;;
  esac
}

# The last line of the SDK manager's log that is no progress bar.
last_line() {
  tr '\r' '\n' <"$log" | sed -E '/^[[:space:]]*$/d; /^\[[= ]*\] /d' | tail -n 1
}

# Installs a package, or updates it to the newest stable one, as the
# emulator action asks for it.
install() {
  local package=$1 kind=$2 folder=$3 pause=$retry_pause try code problem
  for ((try = 1; try <= install_tries; try++)); do
    code=0
    "$sdkmanager" --install "$package" --channel=0 >"$log" 2>&1 || code=$?
    if [ "$code" -ne 0 ]; then
      problem="the SDK manager ended with $code: $(last_line)"
    else
      problem=$(missing "$kind")
      [ -n "$problem" ] || return 0
    fi
    echo "try $try of $install_tries to install $package failed, $problem" >&2
    # A package the cache brought whole stays, for a try that failed only to
    # reach the repository.
    [ -z "$(missing "$kind")" ] || rm -rf "$folder"
    rm -rf "$sdk/.temp" "$sdk/.downloadIntermediates"
    if ((try < install_tries)); then
      sleep "$pause"
      pause=$((pause * 2))
    fi
  done
  echo "$package did not install" >&2
  return 1
}

# The revision of the package in this folder.
revision() {
  sed -nE 's/^Pkg\.Revision=([0-9.]+)\r?$/\1/p' "$1/source.properties"
}

# The emulator action accepts the licenses too, right after this. yes fails
# once the SDK manager stops reading, so only the SDK manager's status counts.
{ yes 2>/dev/null || true; } | "$sdkmanager" --licenses >/dev/null
install emulator emulator "$emulator_dir"
install "$image" image "$image_dir"
echo "emulator $(revision "$emulator_dir"), $image $(revision "$image_dir")" >&2
echo "android-emulator-$api-$target-$arch-$(revision "$emulator_dir")-$(revision "$image_dir")"
