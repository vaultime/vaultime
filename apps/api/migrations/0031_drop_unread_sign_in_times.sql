-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- When an account last signed in, when a refresh token was last used and
-- the user agent a sign-in came with, which nothing reads. A device keeps
-- when it last signed in, which the account's devices list.
ALTER TABLE cloud_accounts DROP COLUMN IF EXISTS last_login_at;
ALTER TABLE cloud_refresh_tokens DROP COLUMN IF EXISTS last_used_at;
ALTER TABLE cloud_refresh_tokens DROP COLUMN IF EXISTS user_agent;
