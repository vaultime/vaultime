-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Every request of a device looks for a live token of its session, which
-- keeps each token it rotated until that expires, so the live ones get an
-- index of their own. Removing a device ends its sessions, which finds their
-- tokens by the device.
CREATE INDEX cloud_refresh_tokens_live_family_idx
    ON cloud_refresh_tokens (family_id) WHERE revoked_at IS NULL;
CREATE INDEX cloud_refresh_tokens_device_id_idx ON cloud_refresh_tokens (device_id);
