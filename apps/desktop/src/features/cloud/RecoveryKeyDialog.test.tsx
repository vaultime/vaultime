// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { RecoveryKeyDialog } from "./RecoveryKeyDialog";

const dialog = vi.hoisted(() => ({ save: vi.fn<() => Promise<string | null>>() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), CAN: { saveFiles: true } }));
const core = vi.hoisted(() => ({ cloudSaveRecoveryKey: vi.fn(async (path: string) => path) }));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));

const KEY = "7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G";

function renderKey(replaced = false, exposed: string | null = null, unsettled: string | null = null) {
  const dismissRecoveryKey = vi.fn();
  const dialog = (shown: boolean) => {
    const recoveryKey = shown ? { key: KEY, replaced, exposed, unsettled } : null;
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
  it("closes only once the player says they keep it", () => {
    const dismiss = renderKey();
    expect(screen.getByText(KEY).previousElementSibling?.textContent).toBe("Recovery key");
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    const done = screen.getByRole("button", { name: "Done" });
    expect(done).toHaveProperty("disabled", true);

    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(done);
    expect(dismiss).toHaveBeenCalledOnce();
  });

  it("copies a hidden key", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    renderKey(false, "This system cannot keep the window out of screenshots, so the key stays hidden.");
    expect(screen.queryByText(KEY)).toBeNull();
    expect(screen.getByRole("alert").textContent).toContain("Show it only while nobody records");
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(KEY));
    fireEvent.click(screen.getByRole("button", { name: "Show anyway" }));
    expect(screen.getByText(KEY)).toBeTruthy();
  });

  it("copies the key and says where the core saved it", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    dialog.save.mockResolvedValueOnce("/home/anna/vaultime");
    core.cloudSaveRecoveryKey.mockResolvedValueOnce("/home/anna/vaultime.txt");
    renderKey(true);
    expect(screen.getByText(/earlier recovery key no longer works/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(await screen.findByRole("button", { name: "Copied" })).toBeTruthy();
    expect(writeText).toHaveBeenCalledWith(KEY);

    fireEvent.click(screen.getByRole("button", { name: "Save as file" }));
    const path = await screen.findByText("/home/anna/vaultime.txt");
    expect(path.parentElement!.textContent).toBe("Saved to /home/anna/vaultime.txt.");
    expect(path.className).toContain("font-mono");
    await waitFor(() => expect(core.cloudSaveRecoveryKey).toHaveBeenCalledWith("/home/anna/vaultime", KEY));
  });

  it("asks to keep both keys", () => {
    renderKey(true, null, "the server's answer got lost, so Vaultime could not tell whether this recovery key replaced the one you saved before. Keep both.");
    expect(screen.getByText(/The server's answer got lost, so Vaultime could not tell .* Keep both/)).toBeTruthy();
    expect(screen.queryByText(/no longer works/)).toBeNull();
  });

  it("saves nothing when the player cancels the save dialog", async () => {
    core.cloudSaveRecoveryKey.mockClear();
    dialog.save.mockResolvedValueOnce(null);
    renderKey();
    fireEvent.click(screen.getByRole("button", { name: "Save as file" }));
    await waitFor(() => expect(dialog.save).toHaveBeenCalled());
    expect(core.cloudSaveRecoveryKey).not.toHaveBeenCalled();
  });
});
