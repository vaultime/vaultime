#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs the cloud backup round trip of the desktop core against the real API.
# PostgreSQL and the server image of apps/api/Dockerfile run in Docker, the
# desktop test runs on this machine.
#
#   bash scripts/cloud-e2e.sh
#
# Needs Docker, Python and the Rust toolchain. Everything it starts is removed
# again when it ends. VAULTIME_E2E_IMAGE names a server image built already,
# as CI does with a layer cache, which then stays.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
# What a run makes in Docker carries the worktree's name, see
# docker-worktree.sh, so one never starts or removes another's server, and
# Docker picks the ports of its servers, so worktrees run it side by side.
# shellcheck source=scripts/docker-worktree.sh
. "$(dirname "$0")/docker-worktree.sh"
tag=$(worktree_tag "$repo")
prebuilt=${VAULTIME_E2E_IMAGE:-}
image=${prebuilt:-vaultime-e2e-server-$tag}
network=vaultime-e2e-$tag
db=vaultime-e2e-db-$tag
api=vaultime-e2e-api-$tag
# A second API that leaves sign-ups closed, as they are by default, then
# takes accounts only with a sign-up code.
closed_api=vaultime-e2e-api-closed-$tag
signup_code=e2e-sign-up-code
# A third API that answers over https with a certificate of its own, where
# a phone joins an account by QR code.
tls_api=vaultime-e2e-api-tls-$tag
# The port the server listens on in its image.
api_port=8080
# Random bytes in each test secret, as deploy/server/.env.example asks for.
secret_bytes=32
# How long the API gets to answer its health check, in seconds.
health_wait_secs=30
# Log lines of the API shown when something fails.
log_tail_lines=40
python=$(command -v python3 || command -v python)

# Removing with -v takes the /data volume of each API along.
cleanup() {
  docker rm -f -v "$api" "$closed_api" "$tls_api" "$db" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  [ -n "$prebuilt" ] || docker image rm "$image" >/dev/null 2>&1 || true
}
trap cleanup EXIT
cleanup

if [ -z "$prebuilt" ]; then
  echo "== building the server image"
  docker build -q -t "$image" "$repo/apps/api" >/dev/null
fi

echo "== starting PostgreSQL and the API"
docker network create "$network" >/dev/null
# The PostgreSQL of deploy/server/compose.yaml.
docker run -d --name "$db" --network "$network" \
  -e POSTGRES_USER=vaultime -e POSTGRES_PASSWORD=e2e -e POSTGRES_DB=vaultime \
  postgres:17-alpine >/dev/null
# Over TCP, so the temporary server of the first start does not count.
until docker exec "$db" pg_isready -h 127.0.0.1 -U vaultime -q; do sleep 1; done

secret() { "$python" -c "import secrets; print(secrets.token_hex($secret_bytes))"; }
field() { "$python" -c "import json, sys; print(json.load(sys.stdin)['$1'])"; }
# Every API shares the database and this pepper, so an account of 0.7 made
# below renews its sign-in at each of them.
pepper=$(secret)
# And this key of the hashes the server keeps.
hash_secret=$(secret)
# The password each account of 0.7 signed in with, and its hash as a server
# of 0.7 kept it. The tests of apps/api use the same.
old_password="an old password 1"
# shellcheck disable=SC2016 # the hash's $ signs are its own, not expansions
old_password_hash='$argon2id$v=19$m=19456,t=2,p=1$D5768hA4mhTR3UVbNcmMGA$Eoy+8v4fZNGW45j2sDzKmcYyVuBABhoIeNER/onhj7U'

# Makes an account of 0.7 named $1 with its password and a sign-in, as a
# server of 0.7 left it, since a server of today makes none. Prints its id
# and refresh token.
old_account() {
  local refresh hash id
  refresh=$(secret)
  hash=$(printf '%s%s' "$pepper" "$refresh" | sha256sum | cut -d' ' -f1)
  id=$(docker exec "$db" psql -U vaultime -d vaultime -tAq -v ON_ERROR_STOP=1 -c "
    WITH account AS (
      INSERT INTO cloud_accounts (username) VALUES ('$1') RETURNING id
    ), password AS (
      INSERT INTO cloud_account_passwords (account_id, password_hash)
      SELECT id, '$old_password_hash' FROM account
    ), token AS (
      INSERT INTO cloud_refresh_tokens (account_id, family_id, token_hash, expires_at)
      SELECT id, gen_random_uuid(), '$hash', NOW() + INTERVAL '30 days' FROM account
    )
    SELECT id FROM account")
  printf '%s %s\n' "$id" "$refresh"
}

# A sign-up whose keys are placeholders, so it shows how far the server let
# it come: 403 for a missing or wrong code, 400 for the keys past the code.
# Further arguments add JSON fields.
sign_up_with() {
  curl -s -o /dev/null -w '%{http_code}' -X POST "$1/v2/auth/signup" -H "content-type: application/json" \
    -d "{\"username\":\"e2e\",\"kdf\":{\"salt\":\"00\",\"memory_kib\":1,\"passes\":1,\"lanes\":1},
      \"login_key\":\"00\",\"recovery_login_key\":\"00\",\"password_wrap\":\"00\",
      \"recovery_wrap\":\"00\",\"key_id\":\"00\",\"signing_key\":\"00\",
      \"device\":{\"client_device_id\":\"pc\",\"device_name\":\"PC\",\"platform\":\"linux\",
      \"app_version\":\"0.8.0\"}${2:-}}"
}

# The address of the API in container $1 on this machine, at the port
# Docker picked, with the scheme $2.
api_url() {
  local port
  port=$(docker port "$1" "$api_port/tcp" | head -n 1 | sed 's/.*://')
  echo "$2://127.0.0.1:$port"
}

# Starts an API container on a port Docker picks and waits for its health
# check. Further arguments go to docker run. Every API takes backups without
# a pause between them and cleans up unused artwork as soon as the server
# allows.
start_api() {
  local name=$1 health=(curl -fsS)
  shift
  MSYS_NO_PATHCONV=1 docker run -d --name "$name" --network "$network" \
    -p "127.0.0.1::$api_port" \
    -e VAULTIME_DATABASE_URL="postgres://vaultime:e2e@$db:5432/vaultime" \
    -e VAULTIME_ACCESS_TOKEN_SECRET="$(secret)" \
    -e VAULTIME_REFRESH_TOKEN_PEPPER="$pepper" \
    -e VAULTIME_HASH_SECRET="$hash_secret" \
    -e VAULTIME_MIN_BACKUP_INTERVAL_SECONDS=0 \
    -e VAULTIME_STALE_PENDING_BACKUP_SECONDS=180 \
    "$@" "$image" >/dev/null
  # One with its own certificate answers over https, which curl takes on trust here.
  case " $* " in
    *VAULTIME_OWN_CERTIFICATE=true*) health+=(-k "$(api_url "$name" https)/healthz") ;;
    *) health+=("$(api_url "$name" http)/healthz") ;;
  esac
  await_api "$name" "${health[@]}"
}

# Waits until the API in container $1 passes the health check that follows.
await_api() {
  local name=$1
  shift
  for _ in $(seq 1 "$health_wait_secs"); do
    "$@" >/dev/null 2>&1 && return 0
    sleep 1
  done
  docker logs "$name" 2>&1 | tail -"$log_tail_lines"
  echo "$name did not come up" >&2
  return 1
}

# Fails when the API in container $1 logged an error. Some failures, like a
# failed artwork cleanup, are only logged. Logs that do not read, as of a
# container that is gone, fail too.
no_errors() {
  local logs
  if ! logs=$(docker logs "$1" 2>&1); then
    printf '%s\n' "$logs" >&2
    echo "the logs of $1 did not read" >&2
    return 1
  fi
  if grep "ERROR" <<<"$logs"; then
    echo "$1 logged errors" >&2
    return 1
  fi
}

echo "== sign-ups closed by default"
start_api "$closed_api"
closed_url=$(api_url "$closed_api" http)
[ "$(sign_up_with "$closed_url")" = 403 ] \
  || { echo "an API with sign-ups closed took a new account"; exit 1; }
[ "$(curl -fsS "$closed_url/healthz" | field signups_open)" = False ] \
  || { echo "the health check of a closed API said sign-ups were open"; exit 1; }
no_errors "$closed_api"
docker rm -f -v "$closed_api" >/dev/null

echo "== sign-ups with a code"
start_api "$closed_api" -e VAULTIME_OPEN_SIGNUPS=true -e VAULTIME_SIGNUP_CODE="$signup_code"
closed_url=$(api_url "$closed_api" http)
[ "$(curl -fsS "$closed_url/healthz" | field signup_code_required)" = True ] \
  || { echo "the health check of an API with a code did not ask for it"; exit 1; }
[ "$(sign_up_with "$closed_url")" = 403 ] || { echo "an API with a code took an account without one"; exit 1; }
[ "$(sign_up_with "$closed_url" ',"signup_code":"wrong-code-1234"')" = 403 ] \
  || { echo "an API with a code took a wrong one"; exit 1; }
[ "$(sign_up_with "$closed_url" ",\"signup_code\":\"$signup_code\"")" = 400 ] \
  || { echo "an API with a code refused the right one"; exit 1; }
no_errors "$closed_api"
docker rm -f -v "$closed_api" >/dev/null

# The round trip needs two kept backups.
start_api "$api" -e VAULTIME_OPEN_SIGNUPS=true -e VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT=2
url=$(api_url "$api" http)

echo "== refresh token reuse"
renew() { curl -s -w '\n%{http_code}' -X POST "$url/v1/auth/refresh" \
  -H "content-type: application/json" -d "{\"refresh_token\":\"$1\"}"; }
refresh() { renew "$1" | tail -1; }
renewed() { renew "$1" | head -1 | field refresh_token; }
old=$(old_account reuse@example.com)
read -r _ first <<<"$old"
second=$(renewed "$first")
third=$(renewed "$second")
[ "$(refresh "$first")" = 401 ] || { echo "a token whose renewal was used renewed again"; exit 1; }
[ "$(refresh "$third")" = 401 ] || { echo "reusing a token did not end its session"; exit 1; }

echo "== a renewal whose answer got lost"
old=$(old_account retry@example.com)
read -r _ first <<<"$old"
lost=$(renewed "$first")
# The answer of its retry got lost too.
renewed "$first" >/dev/null
again=$(renewed "$first")
next=$(renewed "$again")
# The token of the first answer coming back is a copy in someone else's
# hands, so the whole session ends.
[ "$(refresh "$lost")" = 401 ] || { echo "the unused token of the first renewal still renews"; exit 1; }
[ "$(refresh "$next")" = 401 ] || { echo "a copied token did not end its session"; exit 1; }
[ "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$url/v2/auth/login" -H "content-type: application/json" \
  -d "{\"username\":\"nobody\",\"login_key\":\"$(secret)\"}")" = 401 ] \
  || { echo "an unknown account did not get 401"; exit 1; }

echo "== running the desktop round trip"
# The Tauri build script needs the frontend folder to exist.
mkdir -p "$repo/apps/desktop/dist"
cd "$repo/apps/desktop/src-tauri"
if ! VAULTIME_E2E_API="$url" \
  cargo test --lib artwork_uploads_once_and_restores -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== two PCs merge through the cloud"
if ! VAULTIME_E2E_API="$url" \
  cargo test --lib two_pcs_merge_through_cloud -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== two PCs merge through device sign-ins"
if ! VAULTIME_E2E_API="$url" \
  cargo test --lib merge_through_device_sign_ins -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== an old account moves"
old=$(old_account old@example.com)
read -r old_id old_refresh <<<"$old"
old_session="{\"refresh_token\":\"$old_refresh\",\"user\":{\"id\":\"$old_id\",\"email\":\"old@example.com\"}}"
if ! VAULTIME_E2E_API="$url" VAULTIME_E2E_OLD_SESSION="$old_session" VAULTIME_E2E_OLD_PASSWORD="$old_password" \
  cargo test --lib old_account_keeps_backup_key -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== the sync folder's key through the account"
if ! VAULTIME_E2E_API="$url" \
  cargo test --lib folder_key_round_trip -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== a server with its own certificate"
start_api "$tls_api" -e VAULTIME_OWN_CERTIFICATE=true -e VAULTIME_OPEN_SIGNUPS=true
tls_url=$(api_url "$tls_api" https)
fingerprint=$(docker logs "$tls_api" 2>&1 | grep -oE "([0-9A-F]{2}:){31}[0-9A-F]{2}" | head -n 1 || true)
[ -n "$fingerprint" ] || { echo "the API with its own certificate logged no fingerprint"; exit 1; }
if ! VAULTIME_E2E_API="$tls_url" VAULTIME_E2E_FINGERPRINT="$fingerprint" \
  cargo test --lib logged_fingerprint_trusts_real_server -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$tls_api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== a phone joins by QR code"
if ! VAULTIME_E2E_API="$tls_url" VAULTIME_E2E_FINGERPRINT="$fingerprint" \
  cargo test --lib phone_joins_through_real_server -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$tls_api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
# Docker may pick another port when the container starts again.
docker restart "$tls_api" >/dev/null
await_api "$tls_api" curl -fsSk "$(api_url "$tls_api" https)/healthz"
[ "$(docker logs "$tls_api" 2>&1 | grep -oE "([0-9A-F]{2}:){31}[0-9A-F]{2}" | sort -u)" = "$fingerprint" ] \
  || { echo "the API made a new certificate when it started again"; exit 1; }

# The reused refresh tokens above are expected to log a warning, not an error.
no_errors "$api"
no_errors "$tls_api"
echo "Cloud round trip passed"
