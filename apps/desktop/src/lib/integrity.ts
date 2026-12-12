// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { CLOCK_CHANGE_SECONDS_MAX_MS, DAY_MS, MINUTE_MS, SECOND_MS } from "@/lib/constants";
import { formatHoursMinutes } from "@/lib/time";
import type { EarlierClockCheck, SessionEvent } from "@/lib/types";
import { capitalize } from "@/lib/words";

/** A session event as the log lists it, with how far the clock moved for a flag of an older Vaultime's clock check. */
export type LoggedEvent = SessionEvent & { earlier_clock?: EarlierClockCheck | null };

interface IntegrityMeta {
  label: string;
  description: string;
}

const KNOWN_STATUSES = new Set(["local", "recovered", "suspicious", "edited", "manual"]);

export function normalizeIntegrityStatus(
  status: string | null | undefined,
): string {
  const normalized = status?.toLowerCase().trim();
  if (!normalized) {
    return "local";
  }

  return KNOWN_STATUSES.has(normalized) ? normalized : "local";
}

export function getIntegrityMeta(status: string): IntegrityMeta {
  switch (normalizeIntegrityStatus(status)) {
    case "suspicious":
      return {
        label: "Suspicious",
        description: "The system clock jumped or the record was changed outside Vaultime.",
      };
    case "recovered":
      return {
        label: "Recovered",
        description:
          "Vaultime was closed while the game ran, for example after a crash, and the session was closed on the next start.",
      };
    case "edited":
      return {
        label: "Edited",
        description: "Tracked, then corrected by you. The old times and your reason stay in its history.",
      };
    case "manual":
      return {
        label: "Manual",
        description: "Added by you, not tracked. It counts as active time unless recorded play of the game covers it.",
      };
    case "local":
    default:
      return {
        label: "Local",
        description: "Recorded normally and unchanged since.",
      };
  }
}

/**
 * How far a clock was set, to the nearest second, as durations read: "3s",
 * "1m 30s", "3m", "30m", "2h 05m", and "2 days" within a second of whole days.
 */
export function formatClockChange(ms: number): string {
  const by = Math.abs(ms);
  const days = Math.round(by / DAY_MS);
  if (days > 0 && Math.abs(by - days * DAY_MS) < SECOND_MS) return `${days} ${days === 1 ? "day" : "days"}`;
  const whole = Math.round(by / SECOND_MS) * SECOND_MS;
  if (whole < MINUTE_MS) return `${whole / SECOND_MS}s`;
  const seconds = (whole % MINUTE_MS) / SECOND_MS;
  if (whole < CLOCK_CHANGE_SECONDS_MAX_MS && seconds > 0) {
    return `${Math.floor(whole / MINUTE_MS)}m ${String(seconds).padStart(2, "0")}s`;
  }
  return formatHoursMinutes(whole);
}

/**
 * How far a clock flag says the clock moved in all, as `formatClockChange` words it, rounded up to the next
 * second where seconds show, as a session flags only past two minutes and one just past them never reads
 * "2m". Longer changes round as `formatClockChange` does, so a day still reads "1 day".
 */
export function formatFlaggedChange(ms: number): string {
  const by = Math.abs(ms);
  const shown = by < CLOCK_CHANGE_SECONDS_MAX_MS ? Math.ceil(by / SECOND_MS) * SECOND_MS : by;
  return formatClockChange(Math.sign(ms) * shown);
}

/** "3s back" or "1m 30s ahead" for a change of the clock by `ms`. */
function clockChange(ms: number): string {
  return `${formatClockChange(ms)} ${ms < 0 ? "back" : "ahead"}`;
}

/** How long a pause really lasted, by the clock that counts through sleep where it measured it, else by the wall clock. */
export function pauseMs(payload: Record<string, unknown> | null): number | null {
  if (typeof payload?.since_boot_gap_ms === "number") return payload.since_boot_gap_ms;
  if (typeof payload?.wall_gap_ms !== "number") return null;
  return payload.wall_gap_ms - (typeof payload.clock_step_ms === "number" ? payload.clock_step_ms : 0);
}

/** Why the clock flagged a session, with how far its changes moved it in all where the flag says. */
function clockReason(reason: string, payload: Record<string, unknown> | null): string | null {
  const offset = typeof payload?.offset_ms === "number" ? payload.offset_ms : null;
  switch (reason) {
    case "clock_set_back":
    case "clock_set_ahead": {
      const direction = reason === "clock_set_back" ? "back" : "ahead";
      return offset === null
        ? `The system clock was set ${direction} too far`
        : `The system clock was set ${formatFlaggedChange(offset)} ${direction} in all`;
    }
    case "monotonic_clock_jumped":
      return "Vaultime's own clocks disagreed";
    default:
      return null;
  }
}

/**
 * What an older Vaultime's clock check found where it flagged `event`, as the core worked it out from the
 * session's notes, "The system clock was set 3s back.", `during` the session for a line about it. Null for
 * any other event.
 */
export function earlierClockNote(event: LoggedEvent, during: boolean): string | null {
  const check = event.earlier_clock;
  if (event.event_type !== "integrity_flagged" || !check) return null;
  const reason = parseIntegrityPayload(event.payload_json)?.reason;
  // Rounded up as a flag of this version, as the core judges both by one limit.
  const moved = `${formatFlaggedChange(check.moved_ms)} ${check.moved_ms < 0 ? "back" : "ahead"}`;
  let found: string;
  if (reason === "wall_clock_drift_exceeded") {
    found = `The system clock drifted ${moved} over the session.`;
  } else if (reason === "wall_clock_moved_backwards" || reason === "wall_clock_step_mismatch") {
    found = `The system clock was set ${moved}${during ? " during it" : ""}.`;
  } else {
    return null;
  }
  return check.within_limit ? `${found} Vaultime now notes changes this small and keeps such sessions Local.` : found;
}

function formatIntegrityReason(reason: string | null | undefined): string {
  switch (reason) {
    case "wall_clock_moved_backwards":
      return "The system clock went back";
    case "wall_clock_step_mismatch":
      return "The system clock jumped between two checks";
    case "wall_clock_drift_exceeded":
      return "The system clock ran too fast or too slow over the session";
    case "startup_orphan_cleanup":
      return "Closed when Vaultime started again";
    default:
      return capitalize((reason ?? "local_integrity_issue").replaceAll("_", " "));
  }
}

export function formatIntegrityEventType(eventType: string): string {
  switch (eventType) {
    case "started":
      return "Tracking started";
    case "integrity_flagged":
      return "Flagged";
    case "recovered":
      return "Recovered";
    case "ended":
      return "Tracking ended";
    case "tracking_gap":
      return "Sleep or pause left out";
    case "clock_step":
      return "System clock changed";
    case "corrected":
      return "Corrected";
    case "added_manually":
      return "Added by you";
    default:
      return capitalize(eventType.replaceAll("_", " "));
  }
}

export function parseIntegrityPayload(
  payloadJson: string,
): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(payloadJson) as unknown;
    return parsed && typeof parsed === "object"
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

/** The reason the player gave for a correction or a session added by hand, or "". */
export function playerReason(payload: Record<string, unknown> | null): string {
  return typeof payload?.reason === "string" ? payload.reason.trim() : "";
}

/** The player's words in quotes after a space, so they never run into a time, or "" without any. */
export function quotedReason(reason: string): string {
  return reason ? ` (“${reason}”)` : "";
}

/** The runtime a correction replaced, null when the event does not say. */
export function previousRuntimeMs(payload: Record<string, unknown> | null): number | null {
  const previous = payload?.previous;
  return typeof previous === "object" && previous !== null && "runtime_ms" in previous && typeof previous.runtime_ms === "number"
    ? previous.runtime_ms
    : null;
}

export function getIntegrityEventDetail(event: LoggedEvent): string {
  const payload = parseIntegrityPayload(event.payload_json);
  const reason =
    typeof payload?.reason === "string"
      ? (clockReason(payload.reason, payload) ?? formatIntegrityReason(payload.reason))
      : null;

  switch (event.event_type) {
    case "integrity_flagged":
      return earlierClockNote(event, false) ?? reason ?? "Marked as suspicious";
    case "recovered":
      return reason ?? "Closed after Vaultime was interrupted";
    case "started":
      return "First entry in the session's record";
    case "corrected": {
      const previousMs = previousRuntimeMs(payload);
      const before = previousMs === null ? null : formatHoursMinutes(previousMs);
      const after = typeof payload?.runtime_ms === "number" ? formatHoursMinutes(payload.runtime_ms) : null;
      const why = quotedReason(playerReason(payload));
      return before && after ? `Changed from ${before} to ${after}${why}` : `Corrected${why}`;
    }
    case "added_manually":
      return `Added by you${quotedReason(playerReason(payload))}`;
    case "ended":
      return "Session closed cleanly";
    case "tracking_gap": {
      const gapMs = pauseMs(payload);
      const step = typeof payload?.clock_step_ms === "number" ? payload.clock_step_ms : 0;
      const moved = step === 0 ? "" : `, and the system clock was set ${clockChange(step)} meanwhile`;
      return gapMs === null
        ? "Time while the computer slept or tracking paused was not counted"
        : `${formatHoursMinutes(gapMs)} not counted while the computer slept or tracking paused${moved}`;
    }
    case "clock_step": {
      const step = typeof payload?.step_ms === "number" ? payload.step_ms : null;
      return step === null ? "The time counts in full." : `Set ${clockChange(step)}. The time counts in full.`;
    }
    default:
      return "Recorded";
  }
}
