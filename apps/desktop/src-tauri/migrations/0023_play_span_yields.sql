-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- A stretch of the time a phone's read yields to a copy of its play ranked
-- above it counts nothing and holds what it yields, so a read tells that
-- time from the time set aside by the stored rows alone. The spans are a
-- cache that the next start builds again.

ALTER TABLE play_spans ADD COLUMN yielded_runtime_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE play_spans ADD COLUMN yielded_active_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE play_spans ADD COLUMN yielded_idle_ms INTEGER NOT NULL DEFAULT 0;
