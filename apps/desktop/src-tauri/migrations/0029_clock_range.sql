-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- Brings back every number of the logical clock of 0018 that an earlier
-- version took from a backup without checking it: one past the latest a
-- backup may carry, half the range (4611686018427387903, `clock::LIMIT`),
-- or one that is no whole number. Such a number stopped the clock or made
-- it fail, and every device now refuses a backup that holds one, so a
-- library left with it could share nothing again.
--
-- Each takes the number of the wall clock at the start of the year 3000
-- (2130161172480000000, `clock::WALL_LIMIT`, which a test checks), the
-- furthest a change made here follows the wall clock. It lies after every
-- number a device writes from a clock set before that year, so a repaired
-- row stays the newest it was, and far enough below the limit that the
-- library counts on from it for good. It is the same on every device, so
-- the copies of one row that several devices took come out alike.
--
-- Repaired rows tie, as their numbers told no real time. Each table then
-- orders them as it orders any tie, the same on every device: status
-- changes by their id, a link's removal over the link, the larger value of
-- a choice and the larger text of a note. Of two links of one game, each
-- device keeps its own, as it did at the stuck number before, until the
-- game is linked again anywhere.
UPDATE game_status_changes SET clock = 2130161172480000000
WHERE typeof(clock) != 'integer' OR clock > 4611686018427387903;
UPDATE session_notes SET clock = 2130161172480000000
WHERE typeof(clock) != 'integer' OR clock > 4611686018427387903;
UPDATE game_links SET clock = 2130161172480000000
WHERE typeof(clock) != 'integer' OR clock > 4611686018427387903;
UPDATE game_unlinks SET clock = 2130161172480000000
WHERE typeof(clock) != 'integer' OR clock > 4611686018427387903;
UPDATE game_choices SET clock = 2130161172480000000
WHERE typeof(clock) != 'integer' OR clock > 4611686018427387903;
