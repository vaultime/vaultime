// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { relaunch } from "@tauri-apps/plugin-process";
import { describe, expect, it, vi } from "vitest";
import { check } from "@tauri-apps/plugin-updater";
import * as api from "@/lib/tauri";
import { useUpdates } from "./update-context";
import { UpdateProvider } from "./UpdateProvider";

vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn(async () => null) }));
vi.mock("@/lib/tauri", () => ({ updatesManagedBy: vi.fn(async () => null) }));

function Probe() {
  const { status, managedBy, error, install } = useUpdates();
  return (
    <>
      <p>
        {status} {managedBy}
      </p>
      {error && <p role="alert">{error}</p>}
      <button type="button" onClick={() => void install()}>
        Install
      </button>
    </>
  );
}

/** An update the website offers, which `downloaded` lets install. */
function offered(downloaded: () => Promise<void> = async () => {}) {
  return { version: "0.9.0", downloadAndInstall: vi.fn(downloaded), close: vi.fn(async () => {}) } as never;
}

describe("UpdateProvider", () => {
  it("checks when updating itself", async () => {
    // This build of Vaultime brings its own updates.
    render(
      <UpdateProvider>
        <Probe />
      </UpdateProvider>,
    );
    await waitFor(() => expect(screen.getByText("current")).toBeTruthy());
    expect(check).toHaveBeenCalled();
  });

  it("leaves updates to package manager", async () => {
    // A package manager such as the AUR installed Vaultime.
    vi.mocked(check).mockClear();
    vi.mocked(api.updatesManagedBy).mockResolvedValueOnce("the AUR");
    render(
      <UpdateProvider>
        <Probe />
      </UpdateProvider>,
    );
    await waitFor(() => expect(screen.getByText("managed the AUR")).toBeTruthy());
    expect(check).not.toHaveBeenCalled();
  });

  it("installs and starts again", async () => {
    const update = offered();
    vi.mocked(check).mockResolvedValue(update);
    render(
      <UpdateProvider>
        <Probe />
      </UpdateProvider>,
    );
    await waitFor(() => expect(screen.getByText("available")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "Install" }));
    await waitFor(() => expect(relaunch).toHaveBeenCalledOnce());
    expect((update as { downloadAndInstall: () => void }).downloadAndInstall).toHaveBeenCalledOnce();
  });

  it("says a failed install", async () => {
    vi.mocked(relaunch).mockClear();
    vi.mocked(check).mockResolvedValue(offered(async () => Promise.reject(new Error("the download broke off"))));
    render(
      <UpdateProvider>
        <Probe />
      </UpdateProvider>,
    );
    await waitFor(() => expect(screen.getByText("available")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "Install" }));
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", "The download broke off");
    expect(screen.getByText("failed")).toBeTruthy();
    expect(relaunch).not.toHaveBeenCalled();
  });
});
