// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { SettingsContext } from "@/features/settings/settings-context";
import { fakeSettings } from "@/test/settings";
import { settle } from "@/test/waits";
import { PauseNotice } from "./PauseNotice";

const core = vi.hoisted(() => ({
  pausesWhenUnused: vi.fn(async () => true),
  openPauseSettings: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => core);

/** The notice with settings that keep what it saves, as the app's do. */
function Notice({ stored = {} }: { stored?: Record<string, string> }) {
  const [values, setValues] = useState(stored);
  const store = async (key: string, value: string) => setValues((before) => ({ ...before, [key]: value }));
  return (
    <SettingsContext.Provider value={fakeSettings(values, { store })}>
      <PauseNotice />
      <output data-testid="stored">{JSON.stringify(values)}</output>
    </SettingsContext.Provider>
  );
}

describe("the line about Android pausing Vaultime", () => {
  it("shows nothing without a pause", async () => {
    // Android would not pause Vaultime here.
    core.pausesWhenUnused.mockResolvedValueOnce(false);
    render(<Notice />);
    await waitFor(() => expect(core.pausesWhenUnused).toHaveBeenCalled());
    // The answer has been drawn by now.
    await settle();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("leads to the pause switch", async () => {
    // The line goes once the player turned the switch off.
    core.pausesWhenUnused.mockResolvedValueOnce(true);
    render(<Notice />);
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(core.openPauseSettings).toHaveBeenCalledOnce();
    expect(screen.getByText(/Android may pause apps/)).toBeTruthy();

    // Back from Android's settings with the switch off.
    core.pausesWhenUnused.mockResolvedValueOnce(false);
    const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    hidden.mockReturnValue("visible");
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Open settings" })).toBeNull());
    hidden.mockRestore();
  });

  it("remembers the player hid it", async () => {
    // This is for a phone that never pauses apps, and Android is not asked again.
    core.pausesWhenUnused.mockResolvedValueOnce(true);
    render(<Notice />);
    fireEvent.click(await screen.findByRole("button", { name: "Hide the line about pausing" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Open settings" })).toBeNull());
    expect(screen.getByTestId("stored").textContent).toBe('{"pause_notice_hidden":"true"}');

    core.pausesWhenUnused.mockClear();
    render(<Notice stored={{ pause_notice_hidden: "true" }} />);
    await act(async () => {});
    expect(core.pausesWhenUnused).not.toHaveBeenCalled();
  });
});
