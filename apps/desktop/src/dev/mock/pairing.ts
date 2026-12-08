// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Pairing over the network at home. The desktop has a phone that paired
// with it and a laptop it paired with as a guest, a phone the PC it syncs
// with. ?pair=asking lets a phone ask to pair once the code shows,
// ?pair=waiting leaves the laptop's backup waiting for the player, and
// ?pair=locked has the credential store keep the pairing key from a sync.

import { MINUTE_MS } from "@/lib/constants";
import { DEVICE, PHONE } from "@/lib/platform";
import type { MergePreview, PairedDevice, PairingStatus } from "@/lib/types";
import { sampleQrRows } from "./cloud";
import { iso, now, params } from "./scenario";

const asks = params.get("pair") === "asking";
const waits = params.get("pair") === "waiting";
const locked = params.get("pair") === "locked";
const LOCKED_NOTE = `Vaultime could not read this ${DEVICE}'s pairing key without asking, as the system keeps its credential store locked. Pick Unlock, which asks for it.`;
const MOCK_PHONE = "Pixel 9";

const pairedPhone: PairedDevice = {
  device_id: "phone",
  name: MOCK_PHONE,
  platform: "android",
  role: "guest",
  paired_at: iso(now - 3 * 24 * 60 * MINUTE_MS),
  last_sync: iso(now - 20 * MINUTE_MS),
  last_error: locked ? LOCKED_NOTE : null,
  waiting: null,
  locked,
  removed: null,
};

let devices: PairedDevice[] = PHONE
  ? [{ ...pairedPhone, device_id: "desktop", name: "Desktop", platform: "windows", role: "host" }]
  : [
      pairedPhone,
      {
        ...pairedPhone,
        device_id: "laptop",
        name: "Laptop",
        platform: "linux",
        role: "host",
        last_sync: iso(now - 2 * 60 * MINUTE_MS),
        waiting: waits ? "new_key" : null,
      },
    ];
let status: PairingStatus | null = null;

/** Answers the pairing commands as the core would, undefined for any other. */
export function pairingIpc(cmd: string, args: Record<string, unknown>, mergePreview: MergePreview): unknown {
  switch (cmd) {
    case "pairing_devices":
      return devices;
    case "pairing_open":
      status = asks ? { state: "asking", name: MOCK_PHONE, platform: "android", unproven: false } : { state: "open" };
      return {
        text: "vaultime-pair:1?a=192.168.1.20%3A52417&k=preview&x=preview",
        rows: sampleQrRows(),
        address: "192.168.1.20:52417",
        typed: "7K2M 9QXA 4TRB WJ5N 8HCP 3DYF E6V",
        expires_at: iso(now + 5 * MINUTE_MS),
      };
    case "pairing_status":
      return status;
    case "pairing_answer":
      status = args.allow
        ? { state: "paired", name: MOCK_PHONE }
        : { state: "ended", reason: "turned_away" };
      return null;
    case "pairing_cancel_join":
      return true;
    case "pairing_close":
      status = null;
      return null;
    case "pairing_scan_code":
      return null;
    case "pairing_join_scanned":
    case "pairing_join_typed": {
      const host: PairedDevice = { ...pairedPhone, device_id: "desktop", name: "Desktop", platform: "windows", role: "host", last_sync: null };
      devices = [...devices.filter((device) => device.device_id !== host.device_id), host];
      return host;
    }
    case "pairing_sync":
      devices = devices.map((device) =>
        device.device_id === args.deviceId ? { ...device, last_sync: iso(Date.now()), last_error: null } : device,
      );
      return { device_id: String(args.deviceId), merged: null };
    case "pairing_sync_all":
      return [];
    case "pairing_unlock":
      devices = devices.map((device) => (device.locked ? { ...device, locked: false, last_error: null } : device));
      return null;
    case "pairing_remove":
      // A computer hears it at once, a guest on its next sync.
      if (args.role === "host") {
        devices = devices.filter((device) => device.device_id !== args.deviceId || device.role !== args.role);
        return true;
      }
      devices = devices.map((device) =>
        device.device_id === args.deviceId && device.role === args.role ? { ...device, removed: "here" } : device,
      );
      return false;
    case "pairing_forget":
      devices = devices.filter((device) => device.device_id !== args.deviceId || device.role !== args.role);
      return null;
    case "pairing_preview_merge":
      return { ...mergePreview, device_id: String(args.deviceId), device_name: "Laptop", unknown_keys: true };
    case "pairing_merge":
      devices = devices.map((device) => (device.device_id === args.deviceId ? { ...device, waiting: null } : device));
      return {
        device_id: String(args.deviceId),
        device_name: "Laptop",
        sessions_added: 4,
        sessions_grown: 0,
        sessions_vouched: 0,
        failing: 0,
        games_added: 0,
        games_linked: 0,
        safety_backup_path: null,
      };
    case "pairing_discard_merge":
      return null;
    default:
      return undefined;
  }
}
