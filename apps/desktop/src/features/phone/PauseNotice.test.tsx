// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { PauseNotice } from "./PauseNotice";

const core = vi.hoisted(() => ({
  pausesWhenUnused: vi.fn(async () => true),
  openPauseSettings: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => core);

describe("the line about Android pausing Vaultime", () => {
  it("shows nothing while Android would not pause it", async () => {
    core.pausesWhenUnused.mockResolvedValueOnce(false);
    const { container } = render(<PauseNotice />);
    await waitFor(() => expect(core.pausesWhenUnused).toHaveBeenCalled());
    expect(container.textContent).toBe("");
  });

  it("leads to the switch and goes once it is off", async () => {
    core.pausesWhenUnused.mockResolvedValueOnce(true);
    render(<PauseNotice />);
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(core.openPauseSettings).toHaveBeenCalledOnce();
    expect(screen.getByText(/stops Vaultime's daily copy/)).toBeTruthy();

    // Back from Android's settings with the switch off.
    core.pausesWhenUnused.mockResolvedValueOnce(false);
    const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    hidden.mockReturnValue("visible");
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Open settings" })).toBeNull());
    hidden.mockRestore();
  });
});
