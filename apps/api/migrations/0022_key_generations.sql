-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Every change of an account's password or recovery key counts the
-- generation of its keys up. A challenge carries the generation it was
-- issued under, so what was begun before a key change cannot finish after it.
ALTER TABLE cloud_account_keys ADD COLUMN key_generation BIGINT NOT NULL DEFAULT 0;

-- Open challenges know no generation and live only minutes.
DELETE FROM cloud_challenges;
ALTER TABLE cloud_challenges ADD COLUMN key_generation BIGINT NOT NULL;
