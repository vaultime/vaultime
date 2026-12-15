// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AppearanceContext } from "@/features/appearance/appearance-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { UpdateContext, type UpdateState } from "@/features/updates/update-context";
import { saveLogs } from "@/lib/tauri";
import { fakeSettings } from "@/test/settings";
import { AboutSection } from "./AboutSection";

// Android copies the file the core wrote into its cache to the document picked.
const files = vi.hoisted(() => ({
  saveFile: vi.fn(async (_options: unknown, write: (path: string) => Promise<unknown>) => {
    await write("/cache/documents/1/vaultime-log.txt");
    return "vaultime-log.txt";
  }),
}));
vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  PHONE: true,
  DEVICE: "device",
  ANY_DEVICE: "device",
  saveFile: files.saveFile,
}));
vi.mock("@/lib/tauri", () => ({ saveLogs: vi.fn(async () => {}) }));

const updates: UpdateState = {
  status: "current",
  version: null,
  step: null,
  error: null,
  checkedAt: null,
  managedBy: null,
  check: vi.fn(async () => {}),
  install: vi.fn(async () => {}),
};

function renderSection() {
  render(
    <SettingsContext.Provider value={fakeSettings({})}>
      <AppearanceContext.Provider value={{ appearance: { textSize: 100 } } as never}>
        <UpdateContext.Provider value={updates}>
          <AboutSection version="0.8.0" diagnostics={null} release={null} showingWhatsNew={false} onShowWhatsNew={vi.fn()} />
        </UpdateContext.Provider>
      </AppearanceContext.Provider>
    </SettingsContext.Provider>,
  );
}

describe("AboutSection on a phone", () => {
  it("saves the log", async () => {
    renderSection();
    expect(screen.queryByRole("button", { name: "Open the log folder" })).toBeNull();
    // In the row of a report, as a phone has no row of its own for the log.
    expect(screen.queryByText("Logs")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Save the log" }));
    expect(await screen.findByText("Saved to vaultime-log.txt.")).toBeTruthy();
    expect(saveLogs).toHaveBeenCalledWith("/cache/documents/1/vaultime-log.txt");
  });

  it("says a failed save", async () => {
    vi.mocked(saveLogs).mockRejectedValueOnce(new Error("Vaultime has written no log yet."));
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Save the log" }));
    await waitFor(() => expect(screen.getByText("Vaultime has written no log yet.").className).toContain("text-amber"));
  });
});
