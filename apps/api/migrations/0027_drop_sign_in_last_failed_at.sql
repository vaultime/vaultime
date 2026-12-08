-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- When the last try at a name came, which nothing reads. The count starts
-- over by counting_since and waits by retry_after, so the server keeps no
-- more of the tries at a name than those two.
ALTER TABLE cloud_sign_in_failures DROP COLUMN IF EXISTS last_failed_at;
