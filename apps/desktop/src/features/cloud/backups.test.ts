// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";
import type { CloudBackupRecord } from "@/lib/types";
import {
  backupContents,
  backupSize,
  backupSource,
  formatByteSize,
  formatServerAddress,
  formatTimestamp,
  persistCachedBackups,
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
  it("picks unit and decimal", () => {
    // Small values get one decimal, larger ones none.
    expect(formatByteSize(0)).toBe("0 B");
    expect(formatByteSize(512)).toBe("512 B");
    expect(formatByteSize(4.2 * 1024 * 1024)).toBe("4.2 MiB");
    expect(formatByteSize(42 * 1024 * 1024)).toBe("42 MiB");
    expect(formatByteSize(1024 ** 5 * 3)).toBe("3072 TiB");
  });
});

describe("backups", () => {
  it("count stored artwork in size", () => {
    // The artwork is stored apart from the backup.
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

  it("name source PC from payload", () => {
    expect(backupSource(record())).toBeNull();
    const named = record({ metadata_json: { source_device_id: "desktop" } as CloudBackupRecord["metadata_json"] });
    expect(backupSource(named)).toBe("desktop");
  });
});

describe("the list kept for when the server is away", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("survives full storage", () => {
    const setItem = vi.fn(() => {
      throw new DOMException("The quota has been exceeded.", "QuotaExceededError");
    });
    vi.stubGlobal("window", { localStorage: { setItem } });
    expect(() => persistCachedBackups("account-1", [record()])).not.toThrow();
    expect(setItem).toHaveBeenCalledTimes(1);
  });
});

describe("formatServerAddress", () => {
  it("shows address without scheme", () => {
    // An address that does not parse still loses its scheme.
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
