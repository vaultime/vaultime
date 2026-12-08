-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Accounts that were deleted, until the server removed their folder of
-- backups and artwork. A trigger notes each one, whichever way it was
-- deleted, so the server removes only folders it knows lost their account,
-- never one of an account the database merely lacks, as an empty or a
-- wrong one does.
CREATE TABLE cloud_deleted_accounts (
    account_id UUID PRIMARY KEY
);

CREATE FUNCTION cloud_note_deleted_account() RETURNS TRIGGER
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO cloud_deleted_accounts (account_id) VALUES (OLD.id)
    ON CONFLICT (account_id) DO NOTHING;
    RETURN OLD;
END;
$$;

CREATE TRIGGER cloud_accounts_note_deleted
    AFTER DELETE ON cloud_accounts
    FOR EACH ROW EXECUTE FUNCTION cloud_note_deleted_account();
