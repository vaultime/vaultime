#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds the website and installs it on the server, next to the folder the
# release workflow uploads installers to.
#
#   VAULTIME_DEPLOY_HOST=root@server scripts/deploy-site.sh [domain [other ...]]
#
# The site answers at domain, and every other name sends visitors there (see
# deploy/vps/install-site.sh). Without names it is vaultime.org, with its www
# name, vaultime.com, vaultime.net, their www names, codfishcloud.de and
# vaultime.codfishcloud.de, where Vaultime 0.7 and earlier ask for updates, as
# the others. On Windows, set SSH and SCP to the Windows OpenSSH binaries when the
# key lives in the Windows ssh-agent. When ~/.ssh/vaultime-release-upload.pub
# exists (or VAULTIME_RELEASE_KEY names another public key), the release
# workflow may upload installers with it.
set -euo pipefail

host=${VAULTIME_DEPLOY_HOST:?set VAULTIME_DEPLOY_HOST, for example root@your-server}
names=("$@")
if [ ${#names[@]} -eq 0 ]; then
  names=(vaultime.org www.vaultime.org vaultime.com www.vaultime.com vaultime.net www.vaultime.net codfishcloud.de vaultime.codfishcloud.de)
fi
for name in "${names[@]}"; do
  # They reach a root shell on the server, so host names only.
  case $name in
    "" | .* | *[!a-z0-9.-]*) echo "not a host name: $name" >&2; exit 1 ;;
  esac
done
ssh_cmd=${SSH:-ssh}
scp_cmd=${SCP:-scp}

repo="$(cd "$(dirname "$0")/.." && pwd)"
stage="$repo/dist-deploy"
rm -rf "$stage"
mkdir -p "$stage"

payload=(install-site.sh)
cp "$repo/deploy/vps/install-site.sh" "$stage/"

python=$(command -v python3 || command -v python)
"$python" "$repo/scripts/build-site.py" >/dev/null
tar -czf "$stage/site.tar.gz" -C "$repo/dist-site" .
payload+=(site.tar.gz)
release_key=${VAULTIME_RELEASE_KEY:-$HOME/.ssh/vaultime-release-upload.pub}
if [ -f "$release_key" ]; then
  cp "$release_key" "$stage/release-upload.pub"
  payload+=(release-upload.pub)
fi

# A fresh folder only root can enter, so nobody else on the box can swap
# what root runs next.
remote_dir=$("$ssh_cmd" "$host" 'mktemp -d /tmp/vaultime-deploy.XXXXXXXX')
# Windows OpenSSH wants Windows paths.
local_path() { cygpath -w "$1" 2>/dev/null || echo "$1"; }
files=()
for file in "${payload[@]}"; do files+=("$(local_path "$stage/$file")"); done
"$scp_cmd" -q "${files[@]}" "$host:$remote_dir/"
quoted_names=$(printf " '%s'" "${names[@]}")
"$ssh_cmd" "$host" "bash '$remote_dir/install-site.sh'$quoted_names; status=\$?; rm -rf '$remote_dir'; exit \$status"
