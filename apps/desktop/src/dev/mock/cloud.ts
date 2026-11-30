// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The cloud server of the preview, with one account and its PCs and backups.

import { DAY_MS, HOUR_MS, MINUTE_MS } from "@/lib/constants";
import { iso, now, params, takeoverPreview } from "@/dev/mock/scenario";
import type { CloudAuthSession, CloudBackupRecord, CloudDevice } from "@/lib/types";

export const MOCK_CLOUD_PASSWORD = "correct horse battery";
export const MOCK_SIGNUP_CODE = "river-lantern-42";
/** Whether the mock server asks for a sign-up code. */
export const mockCodeRequired = ["code", "wrongcode"].includes(params.get("signup") ?? "");
/** The server of the mock account. */
const MOCK_CLOUD_SERVER = "https://vaultime.example.com";

export function cloudSession(): CloudAuthSession {
  return {
    access_token: "preview",
    refresh_token: "preview",
    expires_at: iso(now + 15 * MINUTE_MS),
    refresh_expires_at: iso(now + 30 * DAY_MS),
    user: { id: "account-1", email: "player@example.com" },
    server: MOCK_CLOUD_SERVER,
  };
}

export function cloudBackup(id: string, label: string, daysAgo: number, games: number, sessionCount: number): CloudBackupRecord {
  const uploaded = iso(now - daysAgo * DAY_MS);
  return {
    id,
    label,
    storage_key: id,
    checksum: "preview",
    size_bytes: 180_000 + games * 9_000,
    backup_created_at: uploaded,
    uploaded_at: uploaded,
    status: "complete",
    client_device_id: "preview",
    metadata_json: {
      local_backup_id: id,
      backup_version: 1,
      created_at: uploaded,
      app_version: "0.1.0",
      source_device_id: takeoverPreview ? "laptop" : "preview",
      overall_checksum: "preview",
      games_count: games,
      sessions_count: sessionCount,
      assets_count: games,
      asset_file_count: games,
      archive_format: "tar",
      encryption: "chacha20poly1305",
      archive_checksum: "preview",
      archive_size_bytes: 180_000,
      artwork_bytes: games * 1_200_000,
    },
  };
}

/** How the preview seals a PC name, which only its own mock opens. */
export const MOCK_SEALED = "sealed:";

const cloudDevice: CloudDevice = {
  id: "device-1",
  client_device_id: "preview",
  device_name: "Vaultime Windows Desktop",
  platform: "windows",
  app_version: "0.1.0",
  sealed_name: `${MOCK_SEALED}Desktop`,
  registered_at: iso(now - 40 * DAY_MS),
  last_seen_at: iso(now),
};

function cloudReply(status: number, body: unknown) {
  return { status, body };
}

/** The PCs of the mock account: this one, the laptop, and two from earlier tests whose app sealed no name. */
let mockDevices: CloudDevice[] = [
  cloudDevice,
  { ...cloudDevice, id: "device-laptop", client_device_id: "laptop", sealed_name: `${MOCK_SEALED}Laptop`, last_seen_at: iso(now - 9 * HOUR_MS) },
  { ...cloudDevice, id: "device-test-1", client_device_id: "test-1", sealed_name: null, app_version: "0.5.0", last_seen_at: iso(now - 30 * HOUR_MS) },
  { ...cloudDevice, id: "device-test-2", client_device_id: "test-2", sealed_name: null, app_version: "0.5.0", last_seen_at: iso(now - 29 * HOUR_MS) },
];

/** Answers the cloud API as a server would, so the preview never reaches one. */
export function mockCloud(method: string, path: string, body: Record<string, string>): { status: number; body: unknown } {
  switch (path) {
    case "/v1/auth/refresh":
      return cloudReply(200, cloudSession());
    case "/v1/auth/login":
      if (body.password !== MOCK_CLOUD_PASSWORD) {
        return cloudReply(401, { error: { code: "unauthorized", message: "invalid email or password" } });
      }
      return cloudReply(200, cloudSession());
    case "/v1/auth/signup":
      if (params.get("signup") === "closed") {
        return cloudReply(403, { error: { code: "forbidden", message: "this server takes no new accounts" } });
      }
      if (mockCodeRequired && body.signup_code !== MOCK_SIGNUP_CODE) {
        return cloudReply(403, { error: { code: "forbidden", message: "the sign-up code is not right" } });
      }
      return cloudReply(201, cloudSession());
    case "/v1/auth/password":
      if (body.current_password !== MOCK_CLOUD_PASSWORD) {
        return cloudReply(403, { error: { code: "forbidden", message: "the current password is wrong" } });
      }
      if ((body.new_password ?? "").length < 10) {
        return cloudReply(400, { error: { code: "bad_request", message: "password must be at least 10 characters long" } });
      }
      return cloudReply(200, cloudSession());
    case "/v1/devices/register":
      return cloudReply(200, cloudDevice);
    case "/v1/devices":
      return cloudReply(200, mockDevices);
    case "/v1/backups":
      return cloudReply(200, [cloudBackup("backup-2", "Before the reinstall", 2, 7, 38), cloudBackup("backup-1", "Backup", 16, 6, 24)]);
    case "/v1/storage":
      return cloudReply(200, { backup_bytes: 480_000, artwork_bytes: 8_700_000, limit_bytes: 2048 * 1024 * 1024 });
    default:
      if (path.startsWith("/v1/devices/") && method === "DELETE") {
        mockDevices = mockDevices.filter((each) => each.id !== path.slice("/v1/devices/".length));
        return cloudReply(204, "");
      }
      return cloudReply(404, { error: { code: "not_found", message: "not found" } });
  }
}
