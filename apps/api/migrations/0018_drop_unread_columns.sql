-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Columns no server since 0010 reads or writes. Devices sign with the
-- account's key, and an operator locks an account by its access_state alone.
ALTER TABLE cloud_devices DROP COLUMN IF EXISTS device_public_key;
ALTER TABLE cloud_accounts DROP COLUMN IF EXISTS access_revoked_at;
