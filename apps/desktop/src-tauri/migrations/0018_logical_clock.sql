-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- A logical clock orders the player's changes across devices: status
-- changes, notes, links between games and the removals of links. Each change
-- takes a number above every one the library holds, or the wall clock in
-- milliseconds times 65536 where that is higher, so a change made after
-- another one came in by a merge always counts as later, whatever the clocks
-- of the devices say. Rows from before take the number their time gives.

ALTER TABLE game_status_changes ADD COLUMN clock INTEGER NOT NULL DEFAULT 0;
UPDATE game_status_changes
SET clock = COALESCE(CAST(ROUND((julianday(changed_at) - 2440587.5) * 86400000) AS INTEGER) * 65536, 0);
CREATE INDEX game_status_changes_clock_idx ON game_status_changes(clock);

ALTER TABLE session_notes ADD COLUMN clock INTEGER NOT NULL DEFAULT 0;
UPDATE session_notes
SET clock = COALESCE(CAST(ROUND((julianday(updated_at) - 2440587.5) * 86400000) AS INTEGER) * 65536, 0);
CREATE INDEX session_notes_clock_idx ON session_notes(clock);

ALTER TABLE game_links ADD COLUMN clock INTEGER NOT NULL DEFAULT 0;
UPDATE game_links
SET clock = COALESCE(CAST(ROUND((julianday(linked_at) - 2440587.5) * 86400000) AS INTEGER) * 65536, 0);

-- Links the player removed, so a merge never brings one back from a device
-- that still had it, and a removal travels to every device. A pair of games,
-- the smaller id first, as a removal holds whichever way the link pointed.
-- No reference to the games: a removal also holds for games that come later.
CREATE TABLE game_unlinks (
    game_id       TEXT NOT NULL,
    other_game_id TEXT NOT NULL,
    clock         INTEGER NOT NULL,
    -- The device the player removed it on.
    device_id     TEXT NOT NULL,
    PRIMARY KEY (game_id, other_game_id),
    CHECK (game_id < other_game_id)
);
