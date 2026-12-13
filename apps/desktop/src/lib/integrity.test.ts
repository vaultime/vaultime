// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { SessionEvent } from "@/lib/types";
import {
  formatIntegrityEventType,
  getIntegrityEventDetail,
  getIntegrityMeta,
  normalizeIntegrityStatus,
  parseIntegrityPayload,
} from "./integrity";

function event(event_type: string, payload: unknown = {}): SessionEvent {
  return {
    id: "event",
    session_id: "session",
    sequence: 2,
    event_type,
    event_time_wall: "2026-10-03T18:00:00.000Z",
    event_time_monotonic: null,
    payload_json: typeof payload === "string" ? payload : JSON.stringify(payload),
    hash_prev: null,
    hash_self: null,
    signature: null,
  };
}

describe("trust labels", () => {
  it("unknown statuses show as Local", () => {
    // Missing and blank statuses read as Local too.
    expect(normalizeIntegrityStatus(undefined)).toBe("local");
    expect(normalizeIntegrityStatus("  ")).toBe("local");
    expect(normalizeIntegrityStatus(" Suspicious ")).toBe("suspicious");
    expect(normalizeIntegrityStatus("verified")).toBe("local");
  });

  it("never overstates a local record", () => {
    // Each status gets its own label.
    const labels = ["local", "recovered", "suspicious", "edited", "manual"].map(
      (status) => getIntegrityMeta(status).label,
    );
    expect(labels).toEqual(["Local", "Recovered", "Suspicious", "Edited", "Manual"]);
    expect(getIntegrityMeta("verified").label).toBe("Local");
    for (const status of ["local", "recovered", "suspicious", "edited", "manual"]) {
      expect(getIntegrityMeta(status).description).not.toMatch(/verified|guarantee|proof/i);
    }
  });

  it("says recorded play covers manual time", () => {
    // A device that recorded the same play counts it, and the time added steps aside.
    expect(getIntegrityMeta("manual").description).toMatch(/unless recorded play of the game covers it/);
  });
});

describe("session log", () => {
  it("names known and unknown events", () => {
    // An unknown event type is spelled out from its name.
    expect(formatIntegrityEventType("tracking_gap")).toBe("Sleep or pause left out");
    expect(formatIntegrityEventType("added_manually")).toBe("Added by you");
    expect(formatIntegrityEventType("clock_step")).toBe("System clock changed");
    expect(formatIntegrityEventType("some_new_event")).toBe("Some new event");
  });

  it("reads only object payloads", () => {
    expect(parseIntegrityPayload("{not json")).toBeNull();
    expect(parseIntegrityPayload("3")).toBeNull();
    expect(parseIntegrityPayload("null")).toBeNull();
    expect(parseIntegrityPayload('{"reason":"x"}')).toEqual({ reason: "x" });
  });

  it("says why flagged or recovered", () => {
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "wall_clock_moved_backwards" }))).toBe(
      "The system clock went back",
    );
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "wall_clock_step_mismatch" }))).toBe(
      "The system clock jumped between two checks",
    );
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "wall_clock_drift_exceeded" }))).toBe(
      "The system clock ran too fast or too slow over the session",
    );
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "clock_set_back", offset_ms: -1_803_000 }))).toBe(
      "The system clock was set 30m back in all",
    );
    // Just past the two minutes a session may move, never "2m".
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "clock_set_ahead", offset_ms: 120_001 }))).toBe(
      "The system clock was set 2m 01s ahead in all",
    );
    // A day measured a few milliseconds long still reads as one.
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "clock_set_ahead", offset_ms: 86_400_350 }))).toBe(
      "The system clock was set 1 day ahead in all",
    );
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "clock_set_ahead" }))).toBe(
      "The system clock was set ahead too far",
    );
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "monotonic_clock_jumped" }))).toBe(
      "Vaultime's own clocks disagreed",
    );
    expect(getIntegrityEventDetail(event("integrity_flagged", { reason: "odd_new_reason" }))).toBe("Odd new reason");
    expect(getIntegrityEventDetail(event("integrity_flagged", "{broken"))).toBe("Marked as suspicious");
    expect(getIntegrityEventDetail(event("recovered", { reason: "startup_orphan_cleanup" }))).toBe(
      "Closed when Vaultime started again",
    );
    expect(getIntegrityEventDetail(event("recovered"))).toBe("Closed after Vaultime was interrupted");
  });

  it("explains older clock flags", () => {
    const flag = (reason: string, moved_ms: number, within_limit: boolean) => ({
      ...event("integrity_flagged", { reason, drift_ms: 0 }),
      earlier_clock: { moved_ms, within_limit },
    });
    expect(getIntegrityEventDetail(flag("wall_clock_moved_backwards", -3_000, true))).toBe(
      "The system clock was set 3s back. Vaultime now notes changes this small and keeps such sessions Local.",
    );
    expect(getIntegrityEventDetail(flag("wall_clock_step_mismatch", 1_800_000, false))).toBe(
      "The system clock was set 30m ahead.",
    );
    expect(getIntegrityEventDetail(flag("wall_clock_moved_backwards", -120_400, false))).toBe(
      "The system clock was set 2m 01s back.",
    );
    expect(getIntegrityEventDetail(flag("wall_clock_drift_exceeded", 46_000, true))).toBe(
      "The system clock drifted 46s ahead over the session. Vaultime now notes changes this small and keeps such sessions Local.",
    );
    // Without what the core worked out, the reason alone.
    expect(getIntegrityEventDetail({ ...flag("wall_clock_moved_backwards", 0, true), earlier_clock: null })).toBe(
      "The system clock went back",
    );
  });

  it("words a clock step", () => {
    expect(getIntegrityEventDetail(event("clock_step", { step_ms: -3_000 }))).toBe("Set 3s back. The time counts in full.");
    expect(getIntegrityEventDetail(event("clock_step", { step_ms: 90_000 }))).toBe(
      "Set 1m 30s ahead. The time counts in full.",
    );
    expect(getIntegrityEventDetail(event("clock_step", { step_ms: 180_400 }))).toBe(
      "Set 3m ahead. The time counts in full.",
    );
    expect(getIntegrityEventDetail(event("clock_step", { step_ms: -7_500_000 }))).toBe(
      "Set 2h 05m back. The time counts in full.",
    );
    expect(getIntegrityEventDetail(event("clock_step", { step_ms: 86_400_400 }))).toBe(
      "Set 1 day ahead. The time counts in full.",
    );
    expect(getIntegrityEventDetail(event("clock_step", { step_ms: 89_500 }))).toBe(
      "Set 1m 30s ahead. The time counts in full.",
    );
    expect(getIntegrityEventDetail(event("clock_step", "{broken"))).toBe("The time counts in full.");
  });

  it("shows correction with its reason", () => {
    // The line gives the old and the new time beside the reason.
    const corrected = event("corrected", {
      previous: { runtime_ms: 2 * 3_600_000 + 8 * 60_000 },
      runtime_ms: 45 * 60_000,
      reason: "  Fell asleep ",
    });
    expect(getIntegrityEventDetail(corrected)).toBe("Changed from 2h 08m to 45m (“Fell asleep”)");
    expect(getIntegrityEventDetail(event("corrected", { reason: "" }))).toBe("Corrected");
    expect(getIntegrityEventDetail(event("added_manually", { reason: "On the laptop" }))).toBe(
      "Added by you (“On the laptop”)",
    );
    expect(getIntegrityEventDetail(event("added_manually", { reason: " " }))).toBe("Added by you");
  });

  it("tells gap and clock step", () => {
    // A gap names its length and how far the clock was set meanwhile.
    expect(getIntegrityEventDetail(event("tracking_gap", { wall_gap_ms: 90 * 60_000 }))).toBe(
      "1h 30m not counted while the computer slept or tracking paused",
    );
    expect(getIntegrityEventDetail(event("tracking_gap"))).toBe(
      "Time while the computer slept or tracking paused was not counted",
    );
    // The real length of a pause the clock that counts through sleep measured.
    const stepped = { wall_gap_ms: 2 * 3_600_000 + 40_000, since_boot_gap_ms: 2 * 3_600_000, clock_step_ms: 40_000 };
    expect(getIntegrityEventDetail(event("tracking_gap", stepped))).toBe(
      "2h 00m not counted while the computer slept or tracking paused, and the system clock was set 40s ahead meanwhile",
    );
    expect(getIntegrityEventDetail(event("started"))).toBe("First entry in the session's record");
    expect(getIntegrityEventDetail(event("ended"))).toBe("Session closed cleanly");
    expect(getIntegrityEventDetail(event("anything_else"))).toBe("Recorded");
  });
});
