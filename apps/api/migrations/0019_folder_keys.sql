-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The key of a player's encrypted sync folder, sealed with the account's
-- key, so the account's devices open the folder without a code. The server
-- never holds the key itself. Deleting the account removes the copies.
CREATE TABLE cloud_folder_keys (
    account_id  UUID NOT NULL REFERENCES cloud_accounts(id) ON DELETE CASCADE,
    folder_id   TEXT NOT NULL,
    generation  BIGINT NOT NULL CHECK (generation >= 1),
    key_check   TEXT NOT NULL,
    sealed_key  TEXT NOT NULL,
    changed_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (account_id, folder_id)
);
