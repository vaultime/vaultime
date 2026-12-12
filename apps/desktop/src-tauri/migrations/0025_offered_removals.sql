-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- Tells the marks of games the player removed, which the look for new
-- games never adds again, from the marks of programs a list only showed,
-- which it adds once one of them runs. A mark from before could be either,
-- so each counts as a removal, as it kept its program out before.
ALTER TABLE offered_programs ADD COLUMN removed INTEGER NOT NULL DEFAULT 0;
UPDATE offered_programs SET removed = 1;
