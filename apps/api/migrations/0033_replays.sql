-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The answers of changes an app may send again, as after a lost answer,
-- each under the scope its id was claimed in and a hash of the id. A request
-- claims its id before it changes anything, and its change stores the
-- answer in the same transaction, sealed with a key that comes from the id,
-- which the server keeps no copy of, so the table holds no token that
-- works. A claim runs until its answer is stored or its request ends, and a
-- running claim expires at its deadline. No foreign key names an account or
-- a device, so the answer of a change that ended its own account or session
-- still answers a resend until it expires.
CREATE TABLE cloud_replays (
    scope       TEXT        NOT NULL,
    key_hash    BYTEA       NOT NULL CHECK (octet_length(key_hash) = 32),
    fingerprint BYTEA       NOT NULL CHECK (octet_length(fingerprint) = 32),
    claim       UUID        NOT NULL,
    state       TEXT        NOT NULL CHECK (state IN ('running', 'done')),
    claimed_at  TIMESTAMPTZ NOT NULL,
    status      SMALLINT,
    answer      BYTEA,
    expires_at  TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (scope, key_hash),
    CHECK ((state = 'done') = (status IS NOT NULL AND answer IS NOT NULL))
);

CREATE INDEX cloud_replays_expires_at_idx ON cloud_replays (expires_at);

-- A family of refresh tokens that a request with an id renewed or opened
-- renews strictly from then on: a replaced token renews only as the resend
-- of its own renewal, which that renewal's stored answer gives, and any
-- other use ends the family. Each token of the family carries the mark, so
-- the one presented tells. Families that never sent an id keep renewing a
-- token whose answer got lost while the token handed out for it was never
-- used.
ALTER TABLE cloud_refresh_tokens ADD COLUMN strict_renewal BOOLEAN NOT NULL DEFAULT FALSE;
