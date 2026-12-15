-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- What the player chose for a game, each choice a register with the logical
-- clock of 0018, so the newest change wins on every device in whatever
-- order merges come: its title, whether it is hidden, a favorite, and
-- whether it steps aside for other games. The game's row holds what it
-- shows, worked out from these and the links (db/repo/choices.rs).
--
-- No reference to the game, as game_unlinks: a register of a game a device
-- does not hold yet waits for it, so the older one that comes with the game
-- later loses.
--
-- Clocks: a choice made since takes the clock's next number. -1 marks a
-- flag a game of this library showed set before this migration, which
-- loses to every choice made since and fills in where none was. A merge
-- takes none from a backup made before it (db/repo/choices.rs). i64's
-- lowest number marks a game's own value, kept only while its row shows
-- the choice of a game linked to it, which no merge takes.

CREATE TABLE game_choices (
    game_id TEXT NOT NULL,
    choice  TEXT NOT NULL CHECK (choice IN ('title', 'hidden', 'favorite', 'steps_aside')),
    value   TEXT NOT NULL,
    clock   INTEGER NOT NULL,
    PRIMARY KEY (game_id, choice),
    CHECK (choice = 'title' OR value IN ('0', '1')),
    -- A game's own value keeps its row's title as it is, also a blank one
    -- that a row of an older version may hold, at i64's lowest number.
    CHECK (choice != 'title' OR length(trim(value)) > 0 OR clock = -9223372036854775808)
);

-- The flags this library's own games show set, as a copy of another
-- device's game says only what it showed when it came and was maybe
-- cleared there since. A linked game shows the game it counts as, so its
-- own flags wait in its row until it is unlinked. A title from before
-- tells nothing a device's own row does not, so it stays in the row.
-- Metadata that does not read holds no flag.
INSERT INTO game_choices (game_id, choice, value, clock)
SELECT id, flag.choice, '1', -1
FROM games JOIN (SELECT 'hidden' AS choice
                 UNION ALL SELECT 'favorite' UNION ALL SELECT 'steps_aside') AS flag
WHERE origin_device_id IS NULL
  AND id NOT IN (SELECT game_id FROM game_links)
  AND CASE flag.choice
        WHEN 'hidden' THEN is_hidden = 1
        ELSE CASE WHEN json_valid(metadata_json)
                  THEN json_extract(metadata_json, '$.' || flag.choice) = 1 END
      END;
