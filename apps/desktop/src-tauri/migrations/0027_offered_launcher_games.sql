-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- Games discovery has shown the player, or the player removed, by the id
-- their launcher gives them, beside the programs and folders of
-- offered_programs. A game of a launcher that names only the folder its
-- program lies in, which other games may share, stays out of the look for
-- new games by its id instead of that folder. It belongs to this PC like
-- offered_programs: restores and merges leave it alone.

CREATE TABLE offered_launcher_games (
    launcher_source TEXT NOT NULL,
    launcher_id TEXT NOT NULL,
    -- Whether the player removed the game, which the look never adds
    -- again, where a list only showed it.
    removed INTEGER NOT NULL DEFAULT 0,
    offered_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (launcher_source, launcher_id)
);
