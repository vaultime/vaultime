// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { CloudBackupRecord } from "@/lib/types";
import {
  backupContents,
  backupSize,
  backupSource,
  formatByteSize,
  formatServerAddress,
  formatTimestamp,
} from "./backups";

function record(overrides: Partial<CloudBackupRecord> = {}): CloudBackupRecord {
  return {
    id: "backup-1",
    label: null,
    storage_key: "key",
    checksum: "sum",
    size_bytes: 2048,
    backup_created_at: "2026-10-01T10:00:00Z",
    uploaded_at: "2026-10-01T10:00:05Z",
    status: "complete",
    client_device_id: "client",
    metadata_json: null,
    ...overrides,
  };
}

describe("formatByteSize", () => {
  it("picks the unit and one decimal for small values", () => {
    expect(formatByteSize(0)).toBe("0 B");
    expect(formatByteSize(512)).toBe("512 B");
    expect(formatByteSize(4.2 * 1024 * 1024)).toBe("4.2 MiB");
    expect(formatByteSize(42 * 1024 * 1024)).toBe("42 MiB");
    expect(formatByteSize(1024 ** 5 * 3)).toBe("3072 TiB");
  });
});

describe("backups", () => {
  it("count the artwork stored apart in their size", () => {
    expect(backupSize(record())).toBe("2.0 KiB");
    const withArt = record({ metadata_json: { artwork_bytes: 1024 * 1024 } as CloudBackupRecord["metadata_json"] });
    expect(backupSize(withArt)).toBe("1.0 MiB");
  });

  it("name contents from summaries", () => {
    const summary = { games_count: 1, sessions_count: 12 } as CloudBackupRecord["metadata_json"];
    expect(backupContents(record({ metadata_json: summary }))).toBe("1 game, 12 sessions");
    // As the server leaves one it cleared, or one whose summary does not open.
    const named = { source_device_id: "desktop" } as CloudBackupRecord["metadata_json"];
    expect(backupContents(record({ metadata_json: named }))).toBe("Contents unknown");
    expect(backupContents(record({ metadata_json: {} }))).toBe("Contents unknown");
    expect(backupContents(record())).toBe("Contents unknown");
  });

  it("name the PC they came from only from the payload", () => {
    expect(backupSource(record())).toBeNull();
    const named = record({ metadata_json: { source_device_id: "desktop" } as CloudBackupRecord["metadata_json"] });
    expect(backupSource(named)).toBe("desktop");
  });
});

describe("formatServerAddress", () => {
  it("shows an address without its scheme and copes with a bare one", () => {
    expect(formatServerAddress("https://vaultime.example.org")).toBe("vaultime.example.org");
    expect(formatServerAddress("https://nas.example.org:8443/vaultime")).toBe("nas.example.org:8443/vaultime");
    expect(formatServerAddress("https://not a url")).toBe("not a url");
  });
});

describe("formatTimestamp", () => {
  it("says when nothing is set", () => {
    expect(formatTimestamp(null)).toBe("Not set");
    expect(formatTimestamp("2026-10-01T12:30:00Z")).not.toBe("Not set");
  });
});
