-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The files of backups and images whose rows went, until the hourly cleanup
-- removed them. A trigger notes each one in the transaction that removes
-- its row, whichever way it went, so the cleanup removes only files the
-- server let go of, never one that a database restored from an older dump
-- merely does not name. An image is noted before its file takes its name,
-- and a row that names a noted file takes the note off, so a server stopped
-- in between leaves no file for good. No foreign key names the account, as
-- its check would lock the account's row while a row of the account goes,
-- which deadlocks with a deletion of the account. The notes of a deleted
-- account go with its folder.
CREATE TABLE cloud_removed_files (
    account_id UUID NOT NULL,
    storage_key TEXT NOT NULL,
    PRIMARY KEY (account_id, storage_key)
);

-- The rows a deleted account takes along note nothing, as its whole folder
-- goes.
CREATE FUNCTION cloud_note_removed_file() RETURNS TRIGGER
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO cloud_removed_files (account_id, storage_key)
    SELECT OLD.account_id, OLD.storage_key
    WHERE EXISTS (SELECT 1 FROM cloud_accounts WHERE id = OLD.account_id)
    ON CONFLICT DO NOTHING;
    RETURN OLD;
END;
$$;

CREATE FUNCTION cloud_unnote_stored_file() RETURNS TRIGGER
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM cloud_removed_files
    WHERE account_id = NEW.account_id AND storage_key = NEW.storage_key;
    RETURN NEW;
END;
$$;

CREATE TRIGGER cloud_backups_note_removed_file
    AFTER DELETE ON cloud_backups
    FOR EACH ROW EXECUTE FUNCTION cloud_note_removed_file();

CREATE TRIGGER cloud_blobs_note_removed_file
    AFTER DELETE ON cloud_blobs
    FOR EACH ROW EXECUTE FUNCTION cloud_note_removed_file();

CREATE TRIGGER cloud_backups_unnote_stored_file
    AFTER INSERT ON cloud_backups
    FOR EACH ROW EXECUTE FUNCTION cloud_unnote_stored_file();

CREATE TRIGGER cloud_blobs_unnote_stored_file
    AFTER INSERT ON cloud_blobs
    FOR EACH ROW EXECUTE FUNCTION cloud_unnote_stored_file();
