// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { TrackingDiagnostics } from "./types";
import type { WindowClass } from "./window-class";
import { platformName } from "./words";

/** What a report says about this device. None of it names a game, a path or an account. */
export interface ReportFacts {
  version: string | null;
  diagnostics: TrackingDiagnostics | null;
  /** A phone reads play from the usage history and detects nothing live. */
  phone: boolean;
  windowClass: WindowClass;
  width: number;
  height: number;
  /** The text size: as Android asks for it on a phone, like "1.3", or as Settings picks it on a PC, like "130 %". */
  textSize: string | null;
}

/** The details a player copies into a report, one fact a line. */
export function reportDetails(facts: ReportFacts): string {
  const diagnostics = facts.diagnostics;
  const lines = [
    `Vaultime ${facts.version ?? "unknown"}`,
    `System: ${diagnostics ? `${platformName(diagnostics.platform)}, ${diagnostics.arch}` : "unknown"}`,
  ];
  if (facts.phone) {
    lines.push("Play: read from the usage history");
  } else if (diagnostics) {
    lines.push(
      `Tracking: ${diagnostics.running ? "running" : "stopped"}, checks every ${diagnostics.poll_interval_seconds} s`,
      `Window in front: ${diagnostics.foreground_detection}`,
      `Idle: ${diagnostics.idle_detection}`,
      `Controllers: ${diagnostics.controller_detection}, ${diagnostics.controllers_connected} connected`,
    );
  }
  lines.push(`Window: ${facts.windowClass}, ${Math.round(facts.width)} x ${Math.round(facts.height)}`);
  if (facts.textSize) lines.push(`Text size: ${facts.textSize}`);
  return lines.join("\n");
}
