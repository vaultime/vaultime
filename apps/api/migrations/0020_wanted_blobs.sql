-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Artwork an unfinished backup names that the account lacks. The device
-- that made the backup, which its PC's writer key signed, uploads it next,
-- and the server takes no artwork that no backup of the uploading device
-- waits for, so a token alone cannot fill an account with made-up images.
CREATE TABLE cloud_backup_wanted_blobs (
    backup_id  UUID NOT NULL REFERENCES cloud_backups(id) ON DELETE CASCADE,
    account_id UUID NOT NULL REFERENCES cloud_accounts(id) ON DELETE CASCADE,
    blob_id    TEXT NOT NULL,
    PRIMARY KEY (backup_id, blob_id)
);

CREATE INDEX cloud_backup_wanted_blobs_account_blob_idx
    ON cloud_backup_wanted_blobs(account_id, blob_id);
