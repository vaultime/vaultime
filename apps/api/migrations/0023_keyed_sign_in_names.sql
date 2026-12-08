-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Names of wrong passwords were kept as plain SHA-256 hashes, which a list
-- of likely names reverses. The server now keys them with its hash secret,
-- and the counts start over, as they would within a day.
DELETE FROM cloud_sign_in_failures;
