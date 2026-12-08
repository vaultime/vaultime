-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Wrong sign-up codes the whole server took since the count began, so the
-- code stays slow to guess however many addresses try and across restarts.
-- One row, whose count starts over a day after it began. It names no client
-- and no account.
CREATE TABLE cloud_sign_up_code_failures (
    id             SMALLINT PRIMARY KEY CHECK (id = 1),
    failures       INTEGER NOT NULL,
    counting_since TIMESTAMPTZ NOT NULL
);
