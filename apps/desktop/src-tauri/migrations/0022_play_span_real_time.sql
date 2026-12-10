-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- After a step back of the clock one stretch of it holds two stretches of
-- real time. Each play span keeps where it lay on its PC's own timeline:
-- the start of the PC and the machine it ran on, both bound to the
-- session's PC, and its bounds in milliseconds since that start, so what
-- compares the play of two sessions of one PC goes by when they really ran.
-- NULL where the session names no place. The spans are a cache that the
-- next start builds again.

ALTER TABLE play_spans ADD COLUMN timeline_boot INTEGER;
ALTER TABLE play_spans ADD COLUMN timeline_machine INTEGER;
ALTER TABLE play_spans ADD COLUMN timeline_start INTEGER;
ALTER TABLE play_spans ADD COLUMN timeline_end INTEGER;
