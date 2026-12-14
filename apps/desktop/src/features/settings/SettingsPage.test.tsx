// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { IDLE_SAVE_DELAY_MS } from "@/lib/constants";
import { SETTINGS } from "@/lib/settings";
import { failing, loadSampleData, openApp } from "@/test/app";
import { settle } from "@/test/waits";

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
const calls: [string, Record<string, unknown> | undefined][] = [];

beforeAll(async () => {
  await loadSampleData();
  // Notes each command the page calls, as the core would get it.
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
  const answer = internals.invoke;
  internals.invoke = (cmd, args) => {
    calls.push([cmd, args]);
    return answer(cmd, args);
  };
});

afterEach(() => {
  calls.length = 0;
  failing.clear();
});

const heading = () => screen.findByRole("heading", { level: 1, name: "Settings" }, { timeout: 8000 });

describe("the settings page", () => {
  it("saves nothing over unread settings", { timeout: 20_000 }, async () => {
    failing.add("list_settings");
    openApp("/settings");
    expect(await screen.findByText(/could not read your settings/, undefined, { timeout: 8000 })).toBeTruthy();
    // No switch shows a default as if it were saved.
    expect(screen.queryByRole("switch")).toBeNull();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("switch", { name: "Keep tracking when the window is closed" })).toBeTruthy();
    expect(calls.filter(([cmd]) => cmd === "set_setting")).toEqual([]);
  });

  it("runs an address request once", { timeout: 20_000 }, async () => {
    const { at } = openApp("/settings?do=export-csv#export");
    await heading();
    await waitFor(() => expect(calls.some(([cmd]) => cmd === "plugin:dialog|save")).toBe(true));
    // The address lets it go, so going back does not run it again.
    await waitFor(() => expect(at()).not.toContain("do="));
    await settle();
    expect(calls.filter(([cmd]) => cmd === "plugin:dialog|save")).toHaveLength(1);
  });

  it("saves stepped idle times once", { timeout: 20_000 }, async () => {
    openApp("/settings");
    await heading();
    const more = screen.getByRole("button", { name: "One minute more" });
    for (let step = 0; step < 3; step++) fireEvent.click(more);
    const idleSaves = () =>
      calls.filter(([cmd, args]) => cmd === "set_setting" && args?.key === SETTINGS.idleThreshold.key);
    expect(idleSaves()).toEqual([]);
    await waitFor(() => expect(idleSaves()).toHaveLength(1), { timeout: IDLE_SAVE_DELAY_MS * 4 });
    expect(idleSaves()[0][1]).toMatchObject({ value: "480" });
  });

  it("hiding saves waiting idle time", { timeout: 20_000 }, async () => {
    openApp("/settings");
    await heading();
    fireEvent.click(screen.getByRole("button", { name: "One minute more" }));
    const idleSaves = () =>
      calls.filter(([cmd, args]) => cmd === "set_setting" && args?.key === SETTINGS.idleThreshold.key);
    expect(idleSaves()).toEqual([]);
    // As closing the window to the tray hides it.
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    try {
      document.dispatchEvent(new Event("visibilitychange"));
      expect(idleSaves()).toHaveLength(1);
    } finally {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    }
  });

  it("hiding says failed save", { timeout: 20_000 }, async () => {
    // In the field's section, which goes back to the value saved before.
    openApp("/settings");
    await heading();
    const field = document.getElementById("idle-minutes") as HTMLInputElement;
    const saved = field.value;
    fireEvent.click(screen.getByRole("button", { name: "One minute more" }));
    expect(field.value).not.toBe(saved);
    failing.add("set_setting");
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    try {
      document.dispatchEvent(new Event("visibilitychange"));
    } finally {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    }
    const tracking = screen.getByRole("heading", { level: 2, name: "Tracking" }).closest("section")!;
    expect(await within(tracking).findByText(/set_setting failed/i)).toBeTruthy();
    expect(field.value).toBe(saved);
  });

  it("says a failed switch in its section", { timeout: 20_000 }, async () => {
    openApp("/settings");
    await heading();
    const closeToTray = screen.getByRole("switch", { name: "Keep tracking when the window is closed" });
    const before = closeToTray.getAttribute("aria-checked");
    failing.add("set_setting");
    fireEvent.click(closeToTray);
    const background = screen.getByRole("heading", { level: 2, name: "In the background" }).closest("section")!;
    expect(await within(background).findByText(/set_setting failed/i)).toBeTruthy();
    expect(closeToTray.getAttribute("aria-checked")).toBe(before);
  });

  it("says a failed import in its dialog", { timeout: 20_000 }, async () => {
    // The dialog stays open, so the section behind it would show nothing.
    failing.add("import_steam_playtime");
    openApp("/settings");
    await heading();
    fireEvent.click(screen.getByRole("button", { name: "Import from Steam" }));
    const dialog = await screen.findByRole("dialog", { name: "Playtime from Steam" });
    fireEvent.click(await within(dialog).findByRole("button", { name: /^Add to/ }));
    expect(await within(dialog).findByText(/import_steam_playtime failed/i)).toBeTruthy();
    // Closed, the dialog takes it along instead of leaving it in the section.
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const earlier = screen.getByRole("heading", { level: 2, name: "Earlier playtime" }).closest("section")!;
    expect(within(earlier).queryByText(/import_steam_playtime failed/i)).toBeNull();
  });

  it("shows rest when diagnostics fail", { timeout: 20_000 }, async () => {
    failing.add("get_tracking_diagnostics");
    openApp("/settings");
    await heading();
    expect(await screen.findByText(/Vaultime could not read how it tracks: get_tracking_diagnostics failed/i)).toBeTruthy();
    // The other reads still come through, like the version.
    expect(await screen.findByText(/^Vaultime \d+\.\d+\.\d+$/)).toBeTruthy();
    // Detection shows no state it did not read.
    expect(screen.queryByText("Stopped")).toBeNull();
    failing.clear();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Running")).toBeTruthy();
  });

  it("says a failed tray read", { timeout: 20_000 }, async () => {
    failing.add("tray_status");
    openApp("/settings");
    await heading();
    expect(await screen.findByText(/Vaultime could not tell whether it shows in the tray: tray_status failed/i)).toBeTruthy();
    // Which of the two the login item does is not known then.
    expect(screen.getByText("Starts without a window, so your first game counts too.")).toBeTruthy();
  });
});
