-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The order in which the server took the backups, by a counter of its own,
-- so the newest backup of a PC and the order rotation removes them in never
-- follow a clock that was set back. Backups from before take the order of
-- their upload times.
ALTER TABLE cloud_backups ADD COLUMN taken_order BIGINT;

UPDATE cloud_backups backups
SET taken_order = ordered.position
FROM (
    SELECT id, ROW_NUMBER() OVER (ORDER BY uploaded_at, id) AS position
    FROM cloud_backups
) ordered
WHERE backups.id = ordered.id;

CREATE SEQUENCE cloud_backups_taken_order_seq OWNED BY cloud_backups.taken_order;
SELECT setval(
    'cloud_backups_taken_order_seq',
    COALESCE((SELECT MAX(taken_order) FROM cloud_backups), 0) + 1,
    false
);

ALTER TABLE cloud_backups
    ALTER COLUMN taken_order SET DEFAULT nextval('cloud_backups_taken_order_seq'),
    ALTER COLUMN taken_order SET NOT NULL;
