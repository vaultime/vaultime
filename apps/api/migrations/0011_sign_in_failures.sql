-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Wrong passwords in a row per account name, so a restart does not reset
-- the wait that slows down guessing. Names are kept as hashes, and names
-- of no account count alike, so the wait tells nothing about which exist.
-- No client address is stored.
CREATE TABLE cloud_sign_in_failures (
    name_hash      TEXT PRIMARY KEY,
    failures       INTEGER NOT NULL,
    last_failed_at TIMESTAMPTZ NOT NULL,
    retry_after    TIMESTAMPTZ
);
