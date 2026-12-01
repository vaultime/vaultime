-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The keys of accounts made from Vaultime 0.8 on. The app stretches the
-- password itself, so the server keeps only how it stretched it, hashes of
-- the two login keys it derives, the account key wrapped by the password
-- and by the recovery key, and the public half of the key that signs
-- changes to the account. Never a password. An account without a row is one
-- from 0.7.
CREATE TABLE cloud_account_keys (
    account_id     UUID PRIMARY KEY REFERENCES cloud_accounts(id) ON DELETE CASCADE,
    kdf_salt       TEXT NOT NULL,
    kdf_memory_kib INTEGER NOT NULL,
    kdf_passes     INTEGER NOT NULL,
    kdf_lanes      INTEGER NOT NULL,
    login_hash     TEXT NOT NULL,
    recovery_hash  TEXT NOT NULL,
    password_wrap  TEXT NOT NULL,
    recovery_wrap  TEXT NOT NULL,
    key_id         TEXT NOT NULL,
    signing_key    TEXT NOT NULL,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- A session from 0.8 on belongs to one device, so removing the device ends
-- it. Sessions of 0.7 have none.
ALTER TABLE cloud_refresh_tokens
    ADD COLUMN device_id UUID REFERENCES cloud_devices(id) ON DELETE CASCADE;
