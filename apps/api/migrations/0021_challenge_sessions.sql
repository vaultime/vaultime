-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- A challenge for a change belongs to the session that asked for it, by the
-- family of its refresh tokens, so one session cannot crowd out the
-- challenges of another. Sign-ins and recoveries have no session yet.
-- Open challenges know no session and live only minutes.
DELETE FROM cloud_challenges;
ALTER TABLE cloud_challenges ADD COLUMN family_id UUID;
CREATE INDEX cloud_challenges_family_id_idx ON cloud_challenges(family_id)
    WHERE family_id IS NOT NULL;
