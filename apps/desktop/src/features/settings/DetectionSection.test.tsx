// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { DetectionSection } from "./DetectionSection";

function renderWith(foreground: string) {
  render(
    <DetectionSection
      platform="Linux"
      diagnostics={{
        platform: "linux",
        arch: "x86_64",
        running: true,
        foreground_detection: foreground,
        idle_detection: "wayland_idle",
        controller_detection: "evdev",
        controllers_connected: 0,
        poll_interval_seconds: 5,
      }}
    />,
  );
}

describe("DetectionSection", () => {
  it("names the compositor with X11", () => {
    renderWith("x11+sway_ipc");
    expect(screen.getByText("Sway and X11")).toBeTruthy();
    expect(screen.getByText("Read from Sway, and from X11 for apps that run through XWayland.")).toBeTruthy();
  });

  it("names the compositor alone", () => {
    renderWith("niri_ipc");
    expect(screen.getByText("niri active window")).toBeTruthy();
  });

  it("falls back for unknown labels", () => {
    renderWith("x11+somewhere");
    expect(screen.getByText("Game activity")).toBeTruthy();
  });
});
