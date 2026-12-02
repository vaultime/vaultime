// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { RecoveryKeyDialog } from "./RecoveryKeyDialog";

const platform = vi.hoisted(() => ({ saveFileDialog: vi.fn<() => Promise<string | null>>() }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), ...platform, CAN: { useFiles: true } }));
const core = vi.hoisted(() => ({
  cloudSaveRecoveryKey: vi.fn(async (path: string) => path),
  protectWindow: vi.fn(async (protect: boolean) => void protect),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));

const KEY = "7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G";

function renderKey(replaced = false) {
  const dismissRecoveryKey = vi.fn();
  const dialog = (shown: boolean) => {
    const recoveryKey = shown ? { key: KEY, replaced } : null;
    const cloud = { recoveryKey, dismissRecoveryKey } as unknown as CloudSessionContextValue;
    return (
      <CloudSessionContext.Provider value={cloud}>
        <RecoveryKeyDialog />
      </CloudSessionContext.Provider>
    );
  };
  const view = render(dialog(true));
  dismissRecoveryKey.mockImplementation(() => view.rerender(dialog(false)));
  return dismissRecoveryKey;
}

describe("the recovery key", () => {
  it("keeps the window out of shared screens while it shows", async () => {
    core.protectWindow.mockClear();
    renderKey();
    await waitFor(() => expect(core.protectWindow).toHaveBeenLastCalledWith(true));
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(core.protectWindow).toHaveBeenLastCalledWith(false));
  });

  it("closes only once the player says they keep it", () => {
    const dismiss = renderKey();
    expect(screen.getByLabelText("Recovery key").textContent).toBe(KEY);
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    const done = screen.getByRole("button", { name: "Done" });
    expect(done).toHaveProperty("disabled", true);

    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(done);
    expect(dismiss).toHaveBeenCalledOnce();
  });

  it("copies the key and says where the core saved it", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    platform.saveFileDialog.mockResolvedValueOnce("/home/anna/vaultime");
    core.cloudSaveRecoveryKey.mockResolvedValueOnce("/home/anna/vaultime.txt");
    renderKey(true);
    expect(screen.getByText(/earlier recovery key no longer works/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(await screen.findByRole("button", { name: "Copied" })).toBeTruthy();
    expect(writeText).toHaveBeenCalledWith(KEY);

    fireEvent.click(screen.getByRole("button", { name: "Save as file" }));
    expect(await screen.findByText("Saved to /home/anna/vaultime.txt.")).toBeTruthy();
    await waitFor(() => expect(core.cloudSaveRecoveryKey).toHaveBeenCalledWith("/home/anna/vaultime", KEY));
  });

  it("saves nothing when the player cancels the save dialog", async () => {
    core.cloudSaveRecoveryKey.mockClear();
    platform.saveFileDialog.mockResolvedValueOnce(null);
    renderKey();
    fireEvent.click(screen.getByRole("button", { name: "Save as file" }));
    await waitFor(() => expect(platform.saveFileDialog).toHaveBeenCalled());
    expect(core.cloudSaveRecoveryKey).not.toHaveBeenCalled();
  });
});
