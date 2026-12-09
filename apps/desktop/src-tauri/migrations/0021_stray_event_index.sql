-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- A session's play lies where its clock showed it, which past a step of the
-- clock lies outside its start and end. The events that may place it there
-- are few: the steps a session noted while it ran or in a pause, and the
-- clock flags of older versions. This index holds only those, so lookups
-- by start and end find the few such sessions without reading every event.
-- `playtime::extent::STRAY_EVENTS` names the same condition.

CREATE INDEX idx_session_events_strays ON session_events(session_id)
    WHERE (event_type = 'clock_step'
        OR event_type = 'tracking_gap'
            AND CASE WHEN json_valid(payload_json)
                THEN json_extract(payload_json, '$.clock_step_ms') END IS NOT NULL
        OR event_type = 'integrity_flagged'
            AND CASE WHEN json_valid(payload_json)
                THEN json_extract(payload_json, '$.reason') END
                IN ('wall_clock_moved_backwards', 'wall_clock_step_mismatch',
                    'wall_clock_drift_exceeded'));
