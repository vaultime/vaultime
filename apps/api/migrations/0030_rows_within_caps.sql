-- SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Holds every row to the caps the server checks now, so each list of
-- backups and devices stays within the largest answer an app reads. A
-- server of 0.7 took any label and metadata and sealed names of up to 512
-- hex, and one of 0.8 metadata of up to 64 KiB, which only a client other
-- than Vaultime sent past these caps. No backup goes, only the field past
-- its cap changes.

-- A label is cut to MAX_DEVICE_FIELD_CHARS.
UPDATE cloud_backups SET label = left(label, 200) WHERE char_length(label) > 200;

-- Metadata past MAX_BACKUP_METADATA_BYTES, as every list writes it, keeps
-- only the PC it names, to which a backup's file is bound and by which
-- rotation keeps it, else it is an empty object. Its text here, with a
-- space after each colon and comma, is never shorter than what a list
-- writes, but for a number of 1e16 or more, or -1e16 or less, which a
-- list writes in its shortest form, up to two bytes longer than these
-- digits, as 1.2345678901234568e16 for 12345678901234567.5. So each such
-- number counts two bytes more.
UPDATE cloud_backups
SET metadata_json = CASE
        WHEN jsonb_typeof(metadata_json -> 'source_device_id') = 'string'
            AND char_length(metadata_json ->> 'source_device_id') <= 200
        THEN jsonb_build_object('source_device_id', metadata_json -> 'source_device_id')
        ELSE '{}'::JSONB
    END
WHERE octet_length(metadata_json::TEXT)
    + 2 * jsonb_array_length(jsonb_path_query_array(
        metadata_json, 'strict $.** ? (@.type() == "number" && @.abs() >= 1e16)'))
    > 8192;

-- A sealed name past MAX_SEALED_NAME_CHARS goes, as one that does not open.
UPDATE cloud_devices SET sealed_name = NULL WHERE length(sealed_name) > 400;
