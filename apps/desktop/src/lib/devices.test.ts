// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { at, session } from "@/test/sessions";
import type { Device } from "@/lib/types";
import { STAND_IN_PLATFORM } from "@/lib/constants";
import { continuesAs, isMergedPc, isStandInPc, pcName, recordedElsewhere, setUpAgain } from "./devices";

function device(id: string, name: string | null, mergedAt: string | null = null): Device {
  return { id, platform: "windows", app_version: "0.4.0", key_id: null, registered_at: "", name, merged_at: mergedAt };
}

const standIn: Device = { ...device("lost", null, "2026-10-03T12:00:00Z"), platform: STAND_IN_PLATFORM, app_version: "" };
const devices = [
  device("desktop", "Desktop"),
  device("laptop", "Laptop", "2026-10-03T12:00:00Z"),
  device("old", null),
  standIn,
];

describe("devices", () => {
  it("names PC, else its id", () => {
    expect(pcName(devices, "laptop")).toBe("Laptop");
    expect(pcName(devices, "old")).toBe("old");
    expect(pcName(devices, "unknown")).toBe("unknown");
  });

  it("knows stand-in PC", () => {
    expect(isStandInPc(standIn)).toBe(true);
    expect(isStandInPc(devices[1])).toBe(false);
    expect(isStandInPc(undefined)).toBe(false);
  });

  it("names only another PC", () => {
    // A session recorded on this PC names no PC.
    const here = session(at(2026, 10, 2, 18), 60, { device_id: "desktop" });
    const there = session(at(2026, 10, 2, 18), 60, { device_id: "laptop" });
    expect(recordedElsewhere(here, devices, "desktop")).toBeNull();
    expect(recordedElsewhere(there, devices, "desktop")).toBe("Laptop");
    expect(recordedElsewhere(there, devices, null)).toBeNull();
  });

  it("knows which PCs came by merge", () => {
    expect(isMergedPc(devices, "laptop")).toBe(true);
    expect(isMergedPc(devices, "old")).toBe(false);
  });

  it("names PC it continues as", () => {
    expect(continuesAs({ device_id: "desktop", name: "Desktop" })).toBe("This PC continues as Desktop.");
    expect(continuesAs({ device_id: "desktop", name: null })).toBe(
      "This PC continues as the PC that made this backup.",
    );
  });

  it("asks if set up again", () => {
    // The restore asks whether this PC is the backup's PC set up again.
    expect(setUpAgain({ device_id: "desktop", name: "Desktop" })).toBe("This is Desktop, set up again");
    expect(setUpAgain({ device_id: "desktop", name: null })).toBe(
      "This PC is the one that made this backup, set up again",
    );
    expect(setUpAgain(null)).toBe("This PC is the one that made this backup, set up again");
  });
});
