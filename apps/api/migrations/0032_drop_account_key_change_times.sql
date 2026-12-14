-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- When an account's password or recovery key last changed, which nothing
-- reads. The generation of its keys tells one change from the next.
ALTER TABLE cloud_account_keys DROP COLUMN IF EXISTS updated_at;
