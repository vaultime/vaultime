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
prebuilt=${VAULTIME_E2E_IMAGE:-}
image=${prebuilt:-vaultime-e2e-server}
network=vaultime-e2e
db=vaultime-e2e-db
api=vaultime-e2e-api
port=19005
# A second API with little storage, to see old backups make room.
small_api=vaultime-e2e-api-small
small_port=19006
# Its storage and largest backup, in bytes.
small_account_bytes=3145728
small_backup_bytes=4194304
# Its grace for a retried refresh, short so the test can wait it out.
small_grace_secs=2
# A third API that leaves sign-ups closed, as they are by default, then
# takes accounts only with a sign-up code.
closed_api=vaultime-e2e-api-closed
closed_port=19007
signup_code=e2e-sign-up-code
# A fourth API that answers over https with a certificate of its own, where
# a phone joins an account by QR code.
tls_api=vaultime-e2e-api-tls
tls_port=19008
# The port the server listens on in its image.
api_port=8080
# Random bytes in each test secret, as deploy/server/.env.example asks for.
secret_bytes=32
# How long the API gets to answer its health check, in seconds.
health_wait_secs=30
# Log lines of the API shown when something fails.
log_tail_lines=40
url="http://127.0.0.1:$port"
python=$(command -v python3 || command -v python)

# Removing with -v takes the /data volume of each API along.
cleanup() {
  docker rm -f -v "$api" "$small_api" "$closed_api" "$tls_api" "$db" >/dev/null 2>&1 || true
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

# Starts an API container on a host port and waits for its health check.
# Further arguments go to docker run. Every API takes backups without a pause
# between them and cleans up unused artwork at once.
start_api() {
  local name=$1 host_port=$2 health=(curl -fsS)
  shift 2
  # One with its own certificate answers over https, which curl takes on trust here.
  case " $* " in
    *VAULTIME_OWN_CERTIFICATE=true*) health+=(-k "https://127.0.0.1:$host_port/healthz") ;;
    *) health+=("http://127.0.0.1:$host_port/healthz") ;;
  esac
  MSYS_NO_PATHCONV=1 docker run -d --name "$name" --network "$network" \
    -p "127.0.0.1:$host_port:$api_port" \
    -e VAULTIME_DATABASE_URL="postgres://vaultime:e2e@$db:5432/vaultime" \
    -e VAULTIME_ACCESS_TOKEN_SECRET="$(secret)" \
    -e VAULTIME_REFRESH_TOKEN_PEPPER="$(secret)" \
    -e VAULTIME_MIN_BACKUP_INTERVAL_SECONDS=0 \
    -e VAULTIME_STALE_PENDING_BACKUP_SECONDS=0 \
    "$@" "$image" >/dev/null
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

echo "== sign-ups closed by default"
start_api "$closed_api" "$closed_port"
closed_url="http://127.0.0.1:$closed_port"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$closed_url/v1/auth/signup" -H "content-type: application/json" \
  -d '{"email":"closed@example.com","password":"e2e-password-1234"}')" = 403 ] \
  || { echo "an API with sign-ups closed took a new account"; exit 1; }
[ "$(curl -fsS "$closed_url/healthz" | field signups_open)" = False ] \
  || { echo "the health check of a closed API said sign-ups were open"; exit 1; }
docker rm -f -v "$closed_api" >/dev/null

echo "== sign-ups with a code"
start_api "$closed_api" "$closed_port" -e VAULTIME_OPEN_SIGNUPS=true -e VAULTIME_SIGNUP_CODE="$signup_code"
[ "$(curl -fsS "$closed_url/healthz" | field signup_code_required)" = True ] \
  || { echo "the health check of an API with a code did not ask for it"; exit 1; }
sign_up_with() {
  curl -s -o /dev/null -w '%{http_code}' -X POST "$closed_url/v1/auth/signup" -H "content-type: application/json" \
    -d "{\"email\":\"$1@example.com\",\"password\":\"e2e-password-1234\"$2}"
}
[ "$(sign_up_with nocode "")" = 403 ] || { echo "an API with a code took an account without one"; exit 1; }
[ "$(sign_up_with wrong ',"signup_code":"wrong-code-1234"')" = 403 ] \
  || { echo "an API with a code took a wrong one"; exit 1; }
[ "$(sign_up_with coded ",\"signup_code\":\"$signup_code\"")" = 201 ] \
  || { echo "an API with a code refused the right one"; exit 1; }
docker rm -f -v "$closed_api" >/dev/null

# The round trip needs two kept backups. A reused refresh token ends its
# session at once here, the grace for a retry has its own check further down.
start_api "$api" "$port" -e VAULTIME_OPEN_SIGNUPS=true \
  -e VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT=2 -e VAULTIME_REFRESH_REUSE_GRACE_SECONDS=0

echo "== creating a test account"
session=$(curl -fsS -X POST "$url/v1/auth/signup" -H "content-type: application/json" \
  -d '{"email":"e2e@example.com","password":"e2e-password-1234"}')
token=$(field access_token <<<"$session")

echo "== refresh token reuse"
refresh() { curl -s -o /dev/null -w '%{http_code}' -X POST "$url/v1/auth/refresh" \
  -H "content-type: application/json" -d "{\"refresh_token\":\"$1\"}"; }
first=$(field refresh_token <<<"$session")
second=$(curl -fsS -X POST "$url/v1/auth/refresh" -H "content-type: application/json" \
  -d "{\"refresh_token\":\"$first\"}" | field refresh_token)
[ "$(refresh "$first")" = 401 ] || { echo "a used refresh token was taken again"; exit 1; }
[ "$(refresh "$second")" = 401 ] || { echo "reusing a token did not end its session"; exit 1; }
[ "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$url/v1/auth/login" -H "content-type: application/json" \
  -d '{"email":"nobody@example.com","password":"wrong-password-1"}')" = 401 ] \
  || { echo "an unknown account did not get 401"; exit 1; }

echo "== running the desktop round trip"
# The Tauri build script needs the frontend folder to exist.
mkdir -p "$repo/apps/desktop/dist"
cd "$repo/apps/desktop/src-tauri"
if ! VAULTIME_E2E_API="$url" VAULTIME_E2E_TOKEN="$token" \
  cargo test --lib artwork_is_uploaded_once_and_restores -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== two PCs merge through the cloud"
if ! VAULTIME_E2E_API="$url" VAULTIME_E2E_TOKEN="$token" \
  cargo test --lib two_pcs_merge_through_the_cloud -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== two PCs merge through device sign-ins"
if ! VAULTIME_E2E_API="$url" \
  cargo test --lib two_pcs_merge_through_device_sign_ins -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== an old account moves"
if ! VAULTIME_E2E_API="$url" \
  cargo test --lib an_old_account_moves_and_its_old_backup_still_merges -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== a server with its own certificate"
start_api "$tls_api" "$tls_port" -e VAULTIME_OWN_CERTIFICATE=true -e VAULTIME_OPEN_SIGNUPS=true
fingerprint=$(docker logs "$tls_api" 2>&1 | grep -oE "([0-9A-F]{2}:){31}[0-9A-F]{2}" | head -n 1 || true)
[ -n "$fingerprint" ] || { echo "the API with its own certificate logged no fingerprint"; exit 1; }
if ! VAULTIME_E2E_API="https://127.0.0.1:$tls_port" VAULTIME_E2E_FINGERPRINT="$fingerprint" \
  cargo test --lib trusted_by_the_fingerprint_in_its_log -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$tls_api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
echo "== a phone joins by QR code"
if ! VAULTIME_E2E_API="https://127.0.0.1:$tls_port" VAULTIME_E2E_FINGERPRINT="$fingerprint" \
  cargo test --lib a_phone_joins_by_qr_code_through_a_real_server -- --ignored --nocapture; then
  echo "== API log"
  docker logs "$tls_api" 2>&1 | tail -"$log_tail_lines"
  exit 1
fi
docker restart "$tls_api" >/dev/null
await_api "$tls_api" curl -fsSk "https://127.0.0.1:$tls_port/healthz"
[ "$(docker logs "$tls_api" 2>&1 | grep -oE "([0-9A-F]{2}:){31}[0-9A-F]{2}" | sort -u)" = "$fingerprint" ] \
  || { echo "the API made a new certificate when it started again"; exit 1; }
register_keys() { curl -s -o /dev/null -w '%{http_code}' -X POST "$url/v1/ledger-keys" \
  -H "authorization: Bearer $token" -H "content-type: application/json" -d "$1"; }
[ "$(register_keys '{"ledger_device_id":"pc","public_keys":["not-a-key"]}')" = 400 ] \
  || { echo "a malformed ledger key was taken"; exit 1; }
[ "$(register_keys '{"ledger_device_id":"","public_keys":[]}')" = 400 ] \
  || { echo "ledger keys without a PC were taken"; exit 1; }

echo "== old backups make room"
small_url="http://127.0.0.1:$small_port"
start_api "$small_api" "$small_port" -e VAULTIME_OPEN_SIGNUPS=true \
  -e VAULTIME_MAX_ACCOUNT_BYTES="$small_account_bytes" \
  -e VAULTIME_MAX_BACKUP_BYTES="$small_backup_bytes" \
  -e VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT=3 \
  -e VAULTIME_REFRESH_REUSE_GRACE_SECONDS="$small_grace_secs"
small_token=$(curl -fsS -X POST "$small_url/v1/auth/signup" -H "content-type: application/json" \
  -d '{"email":"rotation@example.com","password":"e2e-password-1234"}' | field access_token)
"$python" - "$small_url" "$small_token" "$small_account_bytes" <<'EOF'
import hashlib
import json
import os
import sys
import urllib.error
import urllib.request

url, token, account_bytes = sys.argv[1], sys.argv[2], int(sys.argv[3])
MIB = 1024 * 1024


def call(method, path, body=None, content_type="application/json"):
    request = urllib.request.Request(url + path, data=body, method=method)
    request.add_header("authorization", f"Bearer {token}")
    if body is not None:
        request.add_header("content-type", content_type)
    try:
        with urllib.request.urlopen(request) as response:
            return response.status, json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        return error.code, json.loads(error.read() or b"null")


def upload(size):
    content = os.urandom(size)
    checksum = hashlib.sha256(content).hexdigest()
    status, backup = call("POST", "/v1/backups", json.dumps(
        {"checksum": checksum, "backup_created_at": "2026-10-03T12:00:00Z"}).encode())
    assert status == 201, (status, backup)
    status, _ = call("PUT", f"/v1/backups/{backup['id']}/content", content, "application/octet-stream")
    return backup["id"], status


def stored():
    status, backups = call("GET", "/v1/backups")
    assert status == 200, status
    return [backup["id"] for backup in backups if backup["status"] == "complete"]


first, _ = upload(MIB + MIB // 4)
second, _ = upload(MIB + MIB // 4)
third, status = upload(MIB + MIB // 4)
assert status == 200, f"the third backup was turned away: {status}"
kept = stored()
assert first not in kept and second in kept and third in kept, f"the oldest backup did not make room: {kept}"
status, storage = call("GET", "/v1/storage")
assert storage["backup_bytes"] + storage["artwork_bytes"] <= account_bytes, storage

# At the count limit, so a backup turned away must not cost one by count
# either.
fourth, status = upload(MIB // 4)
assert status == 200, f"a small backup was turned away: {status}"
kept = stored()
assert len(kept) == 3, kept

# A backup that does not fit even alone goes, and the older ones stay.
_, status = upload(3 * MIB + MIB // 2)
assert status == 413, f"a backup larger than the storage was kept: {status}"
assert stored() == kept, f"older backups went for a backup that did not fit: {stored()}"
print("old backups made room")
EOF

echo "== a refresh retried right after it renewed"
session=$(curl -fsS -X POST "$small_url/v1/auth/login" -H "content-type: application/json" \
  -d '{"email":"rotation@example.com","password":"e2e-password-1234"}')
renew() { curl -s -w '\n%{http_code}' -X POST "$small_url/v1/auth/refresh" \
  -H "content-type: application/json" -d "{\"refresh_token\":\"$1\"}"; }
first=$(field refresh_token <<<"$session")
lost=$(renew "$first" | head -1 | field refresh_token)
retry=$(renew "$first")
[ "$(tail -1 <<<"$retry")" = 200 ] || { echo "a quick retry of a refresh was refused"; exit 1; }
again=$(head -1 <<<"$retry" | field refresh_token)
next=$(renew "$again")
[ "$(tail -1 <<<"$next")" = 200 ] || { echo "the retried session was ended"; exit 1; }
next=$(head -1 <<<"$next" | field refresh_token)
# The unused token of the first refresh coming back later is a copy in
# someone else's hands, so the whole session ends.
sleep $((small_grace_secs + 1))
[ "$(renew "$lost" | tail -1)" = 401 ] || { echo "the unused token of the first refresh still renews"; exit 1; }
[ "$(renew "$next" | tail -1)" = 401 ] || { echo "a copied token did not end its session"; exit 1; }

echo "== listing and removing devices"
device() { curl -fsS -X POST "$small_url/v1/devices/register" -H "authorization: Bearer $small_token" \
  -H "content-type: application/json" \
  -d "{\"client_device_id\":\"$1\",\"device_name\":\"PC\",\"platform\":\"windows\",\"app_version\":\"0.6.0\"}" | field id; }
keep=$(device "kept-pc")
gone=$(device "removed-pc")
count() { curl -fsS -H "authorization: Bearer $small_token" "$small_url/v1/devices" \
  | "$python" -c "import json, sys; print(len(json.load(sys.stdin)))"; }
[ "$(count)" = 2 ] || { echo "expected two devices"; exit 1; }
remove() { curl -s -o /dev/null -w '%{http_code}' -X DELETE -H "authorization: Bearer $small_token" "$small_url/v1/devices/$1"; }
[ "$(remove "$gone")" = 204 ] || { echo "a device was not removed"; exit 1; }
[ "$(remove "$gone")" = 404 ] || { echo "a removed device was removed again"; exit 1; }
[ "$(count)" = 1 ] || { echo "expected one device after the removal"; exit 1; }
[ "$keep" != "$gone" ] || { echo "two devices got one id"; exit 1; }
# A PC registers its name sealed, which the server keeps as it came.
register_sealed() { curl -s -o /dev/null -w '%{http_code}' -X POST "$small_url/v1/devices/register" \
  -H "authorization: Bearer $small_token" -H "content-type: application/json" \
  -d "{\"client_device_id\":\"kept-pc\",\"device_name\":\"PC\",\"platform\":\"windows\",\"app_version\":\"0.7.0\"$1}"; }
sealed_name() { curl -fsS -H "authorization: Bearer $small_token" "$small_url/v1/devices" \
  | "$python" -c "import json, sys; print(json.load(sys.stdin)[0]['sealed_name'])"; }
[ "$(register_sealed ',"sealed_name":"00ff"')" = 200 ] || { echo "a sealed name was refused"; exit 1; }
[ "$(sealed_name)" = 00ff ] || { echo "the sealed name did not come back"; exit 1; }
[ "$(register_sealed ',"sealed_name":"Laptop"')" = 400 ] || { echo "a plain name was taken as sealed"; exit 1; }
[ "$(register_sealed '')" = 200 ] || { echo "a PC without a sealed name was refused"; exit 1; }
[ "$(sealed_name)" = None ] || { echo "a registration without a sealed name kept the old one"; exit 1; }

echo "== each PC keeps its newest backup"
pcs_token=$(curl -fsS -X POST "$small_url/v1/auth/signup" -H "content-type: application/json" \
  -d '{"email":"pcs@example.com","password":"e2e-password-1234"}' | field access_token)
"$python" - "$small_url" "$pcs_token" <<'EOF'
import hashlib
import json
import os
import sys
import urllib.error
import urllib.request

url, token = sys.argv[1], sys.argv[2]
MIB = 1024 * 1024


def call(method, path, body=None, content_type="application/json"):
    request = urllib.request.Request(url + path, data=body, method=method)
    request.add_header("authorization", f"Bearer {token}")
    if body is not None:
        request.add_header("content-type", content_type)
    try:
        with urllib.request.urlopen(request) as response:
            return response.status, json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        return error.code, json.loads(error.read() or b"null")


def upload(size, pc):
    content = os.urandom(size)
    checksum = hashlib.sha256(content).hexdigest()
    status, backup = call("POST", "/v1/backups", json.dumps({
        "checksum": checksum,
        "backup_created_at": "2026-10-20T12:00:00Z",
        "metadata_json": {"source_device_id": pc},
    }).encode())
    assert status == 201, (status, backup)
    status, _ = call("PUT", f"/v1/backups/{backup['id']}/content", content, "application/octet-stream")
    return backup["id"], status


def stored():
    status, backups = call("GET", "/v1/backups")
    assert status == 200, status
    return [backup["id"] for backup in backups if backup["status"] == "complete"]


for pc, key in [("desk", "a" * 64), ("lap", "b" * 64)]:
    status, _ = call("POST", "/v1/ledger-keys", json.dumps({"ledger_device_id": pc, "public_keys": [key]}).encode())
    assert status == 204, status

lap, _ = upload(MIB + MIB // 4, "lap")
desk_first, _ = upload(MIB + MIB // 4, "desk")
# The desk's own older backup may go, only the laptop's newest has to stay.
desk, status = upload(MIB + MIB // 4, "desk")
assert status == 200, f"a backup that fits beside the other PC's newest was turned away: {status}"
kept = stored()
assert lap in kept and desk in kept and desk_first not in kept, kept

# One that does not fit beside the laptop's newest goes, nothing else does.
_, status = upload(2 * MIB, "desk")
assert status == 413, f"a backup that crowds out another PC's newest was kept: {status}"
assert stored() == kept, stored()

# A name that never registered keys is no PC, so its backup gets no place of
# its own and rotates out like any other.
stray, _ = upload(MIB // 8, "made-up-1")
_, status = upload(MIB // 8, "made-up-2")
assert status == 200, status
kept = stored()
assert lap in kept and desk in kept and stray not in kept, kept
print("each PC kept its newest backup")
EOF

# Some failures, like a failed artwork cleanup, are only logged. The reused
# refresh token above is expected to log a warning, not an error.
if docker logs "$api" 2>&1 | grep "ERROR" || docker logs "$small_api" 2>&1 | grep "ERROR"; then
  echo "The API logged errors"
  exit 1
fi
echo "Cloud round trip passed"
