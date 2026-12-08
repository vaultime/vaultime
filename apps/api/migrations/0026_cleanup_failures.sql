-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Since when the hourly cleanup of an account fails: rotating out old
-- backups, removing unused artwork and the files left behind. Empty while
-- it succeeds. The storage answer reports it to the account's devices.
ALTER TABLE cloud_accounts ADD COLUMN cleanup_failed_at TIMESTAMPTZ;
