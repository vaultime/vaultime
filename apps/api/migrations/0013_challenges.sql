-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- One-time challenges an account's signing key signs: the answer to a
-- sign-in, which lets the app register its device, and the nonces of
-- changes to the account. Kept as hashes for a few minutes, used once.
CREATE TABLE cloud_challenges (
    challenge_hash TEXT PRIMARY KEY,
    account_id     UUID NOT NULL REFERENCES cloud_accounts(id) ON DELETE CASCADE,
    purpose        TEXT NOT NULL,
    expires_at     TIMESTAMPTZ NOT NULL
);

CREATE INDEX cloud_challenges_expires_at_idx ON cloud_challenges(expires_at);
