// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { reportDetails, type ReportFacts } from "./report";

const desktop: ReportFacts = {
  version: "0.8.0",
  diagnostics: {
    platform: "windows",
    arch: "x86_64",
    running: true,
    foreground_detection: "win32_api",
    idle_detection: "win32_api",
    controller_detection: "xinput_hid",
    controllers_connected: 2,
    poll_interval_seconds: 5,
  },
  phone: false,
  windowClass: "expanded",
  width: 1440,
  height: 899.6,
  textSize: "130 %",
};

describe("reportDetails", () => {
  it("lists details of a PC", () => {
    // The version, system, play detection and text size all show.
    expect(reportDetails(desktop)).toBe(
      [
        "Vaultime 0.8.0",
        "System: Windows, x86_64",
        "Tracking: running, checks every 5 s",
        "Window in front: win32_api",
        "Idle: win32_api",
        "Controllers: xinput_hid, 2 connected",
        "Window: expanded, 1440 x 900",
        "Text size: 130 %",
      ].join("\n"),
    );
  });

  it("says phone reads usage history", () => {
    // The phone's text size shows too, and no controllers.
    const text = reportDetails({
      ...desktop,
      diagnostics: { ...desktop.diagnostics!, platform: "android", arch: "aarch64" },
      phone: true,
      windowClass: "compact",
      width: 412,
      height: 915,
      textSize: "1.3",
    });
    expect(text).toContain("System: Android, aarch64");
    expect(text).toContain("Play: read from the usage history");
    expect(text).toContain("Window: compact, 412 x 915");
    expect(text).toContain("Text size: 1.3");
    expect(text).not.toContain("Controllers");
  });

  it("still reports without the core", () => {
    // What the page knows itself still shows when the core did not answer.
    expect(reportDetails({ ...desktop, version: null, diagnostics: null })).toBe(
      ["Vaultime unknown", "System: unknown", "Window: expanded, 1440 x 900", "Text size: 130 %"].join("\n"),
    );
  });
});
