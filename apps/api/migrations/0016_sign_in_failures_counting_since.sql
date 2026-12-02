-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- When a name's count of wrong passwords began. It starts over a day later,
-- so one address, held to a few tries a day, never adds up to the wait alone.
ALTER TABLE cloud_sign_in_failures
    ADD COLUMN counting_since TIMESTAMPTZ NOT NULL DEFAULT NOW();
