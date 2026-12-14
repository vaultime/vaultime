// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The cloud of the preview, as the core answers for it: one account on a
// server, with its PCs and backups.

import { DAY_MS, HOUR_MS, MINUTE_MS } from "@/lib/constants";
import { iso, now, params, signedIn, takeoverPreview } from "@/dev/mock/scenario";
import { MAC } from "@/lib/platform";
import type { CloudAccount, CloudBackupRecord, CloudDevice, OldAccount } from "@/lib/types";

export const MOCK_CLOUD_PASSWORD = "correct horse battery";
export const MOCK_SIGNUP_CODE = "river-lantern-42";
export const MOCK_RECOVERY_KEY = "7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G";
/** Whether the mock server asks for a sign-up code. */
export const mockCodeRequired = ["code", "wrongcode"].includes(params.get("signup") ?? "");
/** The server of the mock account. */
const MOCK_CLOUD_SERVER = "https://vaultime.example.com";
const offline = params.get("offline") === "1";

let account: CloudAccount | null = signedIn ? signedInAs("player") : null;
// ?oldaccount=1 signs this PC in with 0.7, ?oldaccount=nokey without its backup key.
let oldAccount: OldAccount | null = params.has("oldaccount")
  ? { server: MOCK_CLOUD_SERVER, username: "player@example.com", has_backup_key: params.get("oldaccount") !== "nokey" }
  : null;
// ?moved=1: another install backs up as this PC, until it takes its place back.
let writerMoved = params.get("moved") === "1";

function signedInAs(username: string): CloudAccount {
  return { server: MOCK_CLOUD_SERVER, username: username.trim().toLowerCase(), account_id: "account-1" };
}

function refused(kind: string, message: string): never {
  throw { kind, message };
}

function reachable() {
  if (offline) refused("offline", "the cloud server is out of reach.");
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

const cloudDevice: CloudDevice = {
  id: "device-1",
  client_device_id: "preview",
  device_name: "Desktop",
  platform: MAC ? "macos" : "windows",
  app_version: "0.1.0",
  registered_at: iso(now - 40 * DAY_MS),
  last_seen_at: iso(now),
  this_device: true,
};

/** The PCs of the mock account: this one, the laptop, and two from earlier tests whose app sealed no name. */
let mockDevices: CloudDevice[] = [
  cloudDevice,
  { ...cloudDevice, id: "device-laptop", client_device_id: "laptop", device_name: "Laptop", this_device: false, last_seen_at: iso(now - 9 * HOUR_MS) },
  { ...cloudDevice, id: "device-test-1", client_device_id: "test-1", device_name: "Vaultime Windows Desktop", this_device: false, app_version: "0.5.0", last_seen_at: iso(now - 30 * HOUR_MS) },
  { ...cloudDevice, id: "device-test-2", client_device_id: "test-2", device_name: "Vaultime Windows Desktop", this_device: false, app_version: "0.5.0", last_seen_at: iso(now - 29 * HOUR_MS) },
];

// ?link=asking lets a phone ask to join once the code for it shows.
const linkAsks = params.get("link") === "asking";
let phoneLetIn = false;
const MOCK_PHONE = "Pixel 9";
const MOCK_LINK_DIGITS = "482915";

/** The modules of a sample QR code: its three finder squares and a scatter of others. */
export function sampleQrRows(): string[] {
  const size = 29;
  const finder = 7;
  const dark = (x: number, y: number) => {
    for (const [left, top] of [[0, 0], [size - finder, 0], [0, size - finder]]) {
      if (x >= left && x < left + finder && y >= top && y < top + finder) {
        const ring = Math.max(Math.abs(x - left - 3), Math.abs(y - top - 3));
        return ring !== 2;
      }
    }
    return (x * 7 + y * 13 + x * y) % 5 < 2;
  };
  return Array.from({ length: size }, (_, y) => Array.from({ length: size }, (_, x) => (dark(x, y) ? "1" : "0")).join(""));
}

/** The recovery key as the core reads it, without dashes and in any case. */
function sameKey(typed: unknown) {
  const plain = (key: string) => key.replace(/[-\s]/g, "").toUpperCase();
  return plain(String(typed)) === plain(MOCK_RECOVERY_KEY);
}

/** Answers the account and data commands of the cloud as the core would, undefined for any other. */
export function cloudIpc(cmd: string, args: Record<string, unknown>): unknown {
  switch (cmd) {
    case "cloud_account":
      return account;
    case "cloud_old_account":
      return oldAccount;
    case "cloud_pending":
    case "cloud_finish":
    case "cloud_finish_quietly":
      return null;
    case "cloud_sign_in":
      reachable();
      if (args.password !== MOCK_CLOUD_PASSWORD) refused("invalid", "the username or password is wrong.");
      account = signedInAs(String(args.username));
      return null;
    case "cloud_sign_up":
      reachable();
      if (params.get("signup") === "closed") refused("cloud", "this server takes no new accounts");
      if (mockCodeRequired && args.signupCode !== MOCK_SIGNUP_CODE) refused("cloud", "the sign-up code is not right");
      account = signedInAs(String(args.username));
      return { key: MOCK_RECOVERY_KEY };
    case "cloud_recover":
      reachable();
      if (!sameKey(args.recoveryKey)) refused("invalid", "the username or the recovery key is wrong.");
      account = signedInAs(String(args.username));
      return null;
    case "cloud_move_old_account":
      reachable();
      if (!oldAccount) refused("signed_out", "the sign-in of the older Vaultime on this PC no longer works.");
      if (args.oldPassword !== MOCK_CLOUD_PASSWORD) refused("invalid", "the password of the older Vaultime is wrong.");
      if (!oldAccount.has_backup_key && !args.oldPassphrase) {
        refused("invalid", "this account has backups from the older Vaultime. Enter the backup passphrase you used for them, so they move along.");
      }
      account = signedInAs(oldAccount.username);
      oldAccount = null;
      return { key: MOCK_RECOVERY_KEY };
    case "cloud_change_password":
      reachable();
      if (args.current !== MOCK_CLOUD_PASSWORD) refused("invalid", "the current password is wrong.");
      return null;
    case "cloud_new_recovery_key":
      reachable();
      if (args.password !== MOCK_CLOUD_PASSWORD) refused("invalid", "the current password is wrong.");
      return { key: MOCK_RECOVERY_KEY };
    case "cloud_delete_account":
      reachable();
      if (args.password !== MOCK_CLOUD_PASSWORD) refused("invalid", "the current password is wrong.");
      account = null;
      return null;
    case "cloud_save_recovery_key":
      return String(args.path);
    case "cloud_sign_out":
      account = null;
      oldAccount = null;
      return null;
    case "cloud_describe_device":
      return null;
    case "cloud_devices":
      reachable();
      return mockDevices;
    case "cloud_remove_device":
      mockDevices = mockDevices.filter((each) => each.id !== args.deviceId);
      return null;
    case "cloud_backups":
      reachable();
      return [cloudBackup("backup-2", "Before the reinstall", 2, 7, 38), cloudBackup("backup-1", "Backup", 16, 6, 24)];
    case "cloud_storage":
      reachable();
      return {
        backup_bytes: 480_000,
        artwork_bytes: 8_700_000,
        limit_bytes: 2048 * 1024 * 1024,
        cleanup_failing_secs: null,
      };
    case "cloud_delete_backup":
      return null;
    case "cloud_back_up_if_due":
      if (writerMoved) refused("writer_moved", "another Vaultime now backs up as this PC. If this is the one you use, take its place back on the Cloud page.");
      return null;
    case "cloud_reclaim_pc":
      writerMoved = false;
      return null;
    case "cloud_open_link":
      reachable();
      phoneLetIn = false;
      return { text: "vaultime-link:1?preview", rows: sampleQrRows(), expires_at: iso(now + 5 * MINUTE_MS) };
    case "cloud_link_status":
      if (phoneLetIn) return { state: "joined", name: MOCK_PHONE };
      return linkAsks ? { state: "asking", name: MOCK_PHONE, digits: MOCK_LINK_DIGITS, unproven: false } : { state: "waiting" };
    case "cloud_approve_link":
      phoneLetIn = true;
      mockDevices = [
        ...mockDevices,
        { ...cloudDevice, id: "device-phone", client_device_id: "phone", device_name: MOCK_PHONE, platform: "android", this_device: false },
      ];
      return null;
    case "cloud_close_link":
      return null;
    case "cloud_scan_code":
      return null;
    case "cloud_join_link":
      return MOCK_LINK_DIGITS;
    case "cloud_claim_link":
      return "waiting";
    default:
      return undefined;
  }
}
