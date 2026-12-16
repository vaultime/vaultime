-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- A game set aside to come back to takes the status `on_hold`. SQLite keeps
-- a check with its table, so the table is made anew with the wider check and
-- keeps every change it held in its row, with its logical clock. Nothing
-- refers to the table, so the old one may go, and its indexes with it.
--
-- A change whose game is gone, which only a copy made with foreign keys off
-- can leave behind, would stop the copy and keep the database from opening.
-- A library gets a stand-in for each game its sessions name before it
-- migrates (`dangling::fill_before_migrating`), so such a change stays, and
-- one of a game nothing else names goes, as removing its game takes its
-- changes along.

ALTER TABLE game_status_changes RENAME TO game_status_changes_before;

CREATE TABLE game_status_changes (
    id TEXT PRIMARY KEY,
    game_id TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN ('backlog', 'playing', 'on_hold', 'finished', 'dropped', 'none')),
    changed_at TEXT NOT NULL,
    clock INTEGER NOT NULL DEFAULT 0
);

INSERT INTO game_status_changes (rowid, id, game_id, status, changed_at, clock)
    SELECT rowid, id, game_id, status, changed_at, clock FROM game_status_changes_before
    WHERE game_id IN (SELECT id FROM games);

DROP TABLE game_status_changes_before;

CREATE INDEX game_status_changes_game_idx ON game_status_changes(game_id, changed_at);
CREATE INDEX game_status_changes_clock_idx ON game_status_changes(clock);
