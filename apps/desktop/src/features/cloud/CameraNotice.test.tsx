// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DEVICE, warn } from "@/lib/platform";
import { CameraNotice } from "./CameraNotice";
import type { CameraState } from "./scan";

const core = vi.hoisted(() => ({ openAppSettings: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), warn: vi.fn(async () => {}) }));

const INSTEAD = "You can type the code instead.";

function show(camera: CameraState) {
  const retry = vi.fn();
  render(<CameraNotice camera={camera} retry={retry} instead={INSTEAD} />);
  return retry;
}

describe("what keeps the camera from scanning", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("refused camera opens Android settings", () => {
    // The camera is not allowed, so there is nothing to try again.
    show("refused");
    expect(screen.getByRole("alert").textContent).toContain("Vaultime may not use the camera. Allow it in Android's settings.");
    fireEvent.click(screen.getByRole("button", { name: "Open settings" }));
    expect(core.openAppSettings).toHaveBeenCalledOnce();
    expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("logs why settings failed", async () => {
    // Android's settings did not open from the notice.
    core.openAppSettings.mockRejectedValueOnce(new Error("no activity takes it"));
    show("refused");
    fireEvent.click(screen.getByRole("button", { name: "Open settings" }));
    await waitFor(() => expect(warn).toHaveBeenCalledWith("opening Android's settings failed: No activity takes it"));
  });

  it("held camera offers retry", () => {
    // Another app holds the camera, which the player closes first.
    const retry = show("held");
    expect(screen.getByRole("alert").textContent).toContain("Another app uses the camera. Close it, then try again.");
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(retry).toHaveBeenCalledOnce();
  });

  it("failed camera may be busy", () => {
    // The camera did not start, and Try again starts it again.
    const retry = show("failed");
    expect(screen.getByRole("alert").textContent).toContain(
      "The camera is busy or did not start. Close other apps that use it, then try again.",
    );
    expect(screen.queryByText(/Another app uses the camera/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(retry).toHaveBeenCalledOnce();
  });

  it("missing camera offers nothing", () => {
    show("missing");
    expect(screen.getByRole("alert").textContent).toBe(`This ${DEVICE} shows no camera Vaultime can use.`);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it.each(["refused", "held", "failed", "missing"] as const)("names other way for %s", (camera) => {
    show(camera);
    expect(screen.getByText(INSTEAD)).toBeTruthy();
  });

  it("silent while camera works", () => {
    // The camera is starting or already shows its picture.
    for (const camera of ["starting", "on"] as const) {
      const { container, unmount } = render(<CameraNotice camera={camera} retry={vi.fn()} instead={INSTEAD} />);
      expect(container.textContent).toBe("");
      unmount();
    }
  });
});
