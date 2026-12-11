-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- The first text of 0020 read a start whose payload is not JSON as an
-- error and indexed it by another condition than its reads name. A
-- database that ran it gets the index 0020 creates now, so every database
-- has the same one, whichever text of 0020 it ran.
-- `tracking::usage::READ_START` names the same condition.

DROP INDEX IF EXISTS idx_read_starts_by_app;

CREATE INDEX idx_read_starts_by_app
    ON session_events(json_extract(payload_json, '$.package'))
    WHERE sequence = 1
        AND CASE WHEN json_valid(payload_json)
            THEN json_extract(payload_json, '$.source') END = 'android_usage';
