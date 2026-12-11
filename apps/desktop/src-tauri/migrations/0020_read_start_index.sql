-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- Which copy of a phone's play counts is worked out from the copies of one
-- app, and without an index each look read the start of every session.
-- The starts of the sessions a phone's usage read wrote get one by app. A
-- payload that is not JSON names no source, so a damaged start event never
-- fails this migration. `tracking::usage::READ_START` names the same
-- condition.

CREATE INDEX idx_read_starts_by_app
    ON session_events(json_extract(payload_json, '$.package'))
    WHERE sequence = 1
        AND CASE WHEN json_valid(payload_json)
            THEN json_extract(payload_json, '$.source') END = 'android_usage';
