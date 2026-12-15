#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs every test of the cloud server, the ones against PostgreSQL included.
# PostgreSQL runs in Docker, each test gets a database of its own in it.
#
#   bash scripts/api-tests.sh [cargo test arguments]
#
# Needs Docker and the Rust toolchain. The database is removed again when it
# ends.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
# The database of each worktree has a name of its own, see
# docker-worktree.sh, and a port Docker picks, so two worktrees can run
# their tests side by side.
# shellcheck source=scripts/docker-worktree.sh
. "$(dirname "$0")/docker-worktree.sh"
db="vaultime-api-tests-db-$(worktree_tag "$repo")"

cleanup() {
  docker rm -f -v "$db" >/dev/null 2>&1 || true
}
trap cleanup EXIT
cleanup

# The PostgreSQL of deploy/server/compose.yaml. Its databases are thrown
# away, so it does not wait for the disk, which halves the time of the tests.
docker run -d --name "$db" -p "127.0.0.1::5432" \
  -e POSTGRES_USER=vaultime -e POSTGRES_PASSWORD=tests -e POSTGRES_DB=vaultime \
  postgres:17-alpine postgres -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null
port=$(docker port "$db" 5432/tcp | head -n 1 | sed 's/.*://')
# Over TCP, so the temporary server of the first start does not count.
until docker exec "$db" pg_isready -h 127.0.0.1 -U vaultime -q; do sleep 1; done

cd "$repo/apps/api"
DATABASE_URL="postgres://vaultime:tests@127.0.0.1:$port/vaultime" \
  cargo test --features db-tests "$@"
