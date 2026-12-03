// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AppearanceContext } from "@/features/appearance/appearance-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { UpdateContext, type UpdateState } from "@/features/updates/update-context";
import { openUrl } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { fakeSettings } from "@/test/settings";
import { AboutSection } from "./AboutSection";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({ openLogFolder: vi.fn(async () => {}) }));

const updates: UpdateState = {
  status: "current",
  version: null,
  error: null,
  checkedAt: null,
  managedBy: null,
  check: vi.fn(async () => {}),
  install: vi.fn(async () => {}),
};

function renderSection(onError = vi.fn()) {
  render(
    <SettingsContext.Provider value={fakeSettings({})}>
      <AppearanceContext.Provider value={{ appearance: { textSize: 130 } } as never}>
        <UpdateContext.Provider value={updates}>
          <AboutSection
            version="0.8.0"
            diagnostics={{
              platform: "linux",
              arch: "x86_64",
              running: true,
              foreground_detection: "x11",
              idle_detection: "gnome_dbus",
              controller_detection: "evdev",
              controllers_connected: 1,
              poll_interval_seconds: 5,
            }}
            release={null}
            showingWhatsNew={false}
            onShowWhatsNew={vi.fn()}
            onError={onError}
          />
        </UpdateContext.Provider>
      </AppearanceContext.Provider>
    </SettingsContext.Provider>,
  );
  return onError;
}

describe("AboutSection", () => {
  const writeText = vi.fn<(text: string) => Promise<void>>(async () => {});

  beforeEach(() => {
    writeText.mockClear();
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  });

  it("copies the details of the device and nothing about the player", async () => {
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Copy details" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledOnce());
    const text = writeText.mock.calls[0][0];
    expect(text).toContain("Vaultime 0.8.0");
    expect(text).toContain("System: Linux, x86_64");
    expect(text).toContain("Idle: gnome_dbus");
    expect(text).toContain("Controllers: evdev, 1 connected");
    expect(text).toContain("Text size: 130 %");
    // No folder, home or account ever goes along.
    expect(text).not.toMatch(/[\\/]|@|home|users/i);
    expect(await screen.findByText(/Copied\./)).toBeTruthy();
  });

  it("opens the plain issue form, with nothing about the device in the address", () => {
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Open the form" }));
    expect(openUrl).toHaveBeenCalledWith("https://github.com/vaultime/vaultime/issues/new?template=bug_report.yml");
  });

  it("opens the log folder through the core", () => {
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Open the log folder" }));
    expect(api.openLogFolder).toHaveBeenCalledOnce();
  });

  it("says so when the clipboard is refused", async () => {
    writeText.mockRejectedValueOnce(new Error("denied"));
    const onError = renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Copy details" }));
    await waitFor(() => expect(onError).toHaveBeenCalledWith("This system does not let Vaultime use the clipboard."));
  });
});
