-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- A link a signed-in PC opens for a phone to join the account by QR code,
-- for a few minutes. Its id is the hash of the token the QR code holds, so
-- the server never sees the code itself. The phone's request and the grant
-- the PC seals for it stay unreadable to the server. A row stays until it
-- expires, so both sides learn how the link ended.
CREATE TABLE cloud_links (
    id              TEXT PRIMARY KEY,
    account_id      UUID NOT NULL REFERENCES cloud_accounts(id) ON DELETE CASCADE,
    device_id       UUID NOT NULL REFERENCES cloud_devices(id) ON DELETE CASCADE,
    state           TEXT NOT NULL
                    CHECK (state IN ('waiting', 'joined', 'approved', 'claimed', 'ended')),
    request         TEXT,
    approved_device JSONB,
    claim_hash      TEXT,
    "grant"         TEXT,
    session_family  UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at      TIMESTAMPTZ NOT NULL
);

CREATE INDEX cloud_links_account_id_idx ON cloud_links (account_id);
