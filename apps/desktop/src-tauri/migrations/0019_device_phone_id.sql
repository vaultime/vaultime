-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- A phone set up again gets a new device id, so the same phone's play read
-- by two installs of Vaultime looked like two devices' play. Each phone
-- notes an id of its own that every install on it shares, a keyed hash of
-- the id Android gives the app, so its play counts once.

ALTER TABLE devices ADD COLUMN phone_id TEXT;
