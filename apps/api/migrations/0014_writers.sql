-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The key that writes each PC's ledger to the server, and the newest entry
-- of that ledger the server took in, by its sequence and hash. A backup has
-- to continue from that entry and be signed by that key, so a second
-- install that writes as the same PC is refused instead of forking it.
CREATE TABLE cloud_writers (
    account_id       UUID NOT NULL REFERENCES cloud_accounts(id) ON DELETE CASCADE,
    ledger_device_id TEXT NOT NULL,
    writer_key       TEXT NOT NULL,
    head_sequence    BIGINT NOT NULL,
    head_hash        TEXT NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (account_id, ledger_device_id)
);

-- The entry each backup from 0.8 on brought its PC's ledger to, and the key
-- that signed that. Backups of 0.7 have none.
ALTER TABLE cloud_backups
    ADD COLUMN writer_key TEXT,
    ADD COLUMN head_sequence BIGINT,
    ADD COLUMN head_hash TEXT;
