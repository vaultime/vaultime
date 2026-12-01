-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The server sends no mail, so an account is named by a username. Accounts
-- made with an email address keep it as their username.
ALTER TABLE cloud_accounts RENAME COLUMN email TO username;
