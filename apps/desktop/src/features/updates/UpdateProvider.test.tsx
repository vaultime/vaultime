// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { check } from "@tauri-apps/plugin-updater";
import { UPDATE_RESTART_WAIT_MS } from "@/lib/constants";
import * as api from "@/lib/tauri";
import type { UpdateStep } from "@/lib/types";
import { useUpdates } from "./update-context";
import { UpdateProvider } from "./UpdateProvider";

vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn(async () => null) }));
vi.mock("@/lib/tauri", () => ({
  updatesManagedBy: vi.fn(async () => null),
  installUpdate: vi.fn(async (): Promise<string | null> => null),
}));

function Probe() {
  const { status, version, managedBy, step, error, install } = useUpdates();
  return (
    <>
      <p>
        {status} {managedBy}
      </p>
      <p>version {version}</p>
      {step && <p>{step.step === "downloading" ? `${step.percent} % in` : "unpacked"}</p>}
      {error && <p role="alert">{error}</p>}
      <button type="button" onClick={() => void install()}>
        Install
      </button>
    </>
  );
}

/** An update the website offers. */
function offered() {
  return { version: "0.9.0", close: vi.fn(async () => {}) } as never;
}

/** Renders the provider once it found an update and clicks Install. */
async function installOffered() {
  vi.mocked(check).mockResolvedValue(offered());
  render(
    <UpdateProvider>
      <Probe />
    </UpdateProvider>,
  );
  await waitFor(() => expect(screen.getByText("available")).toBeTruthy());
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
}

describe("UpdateProvider", () => {
  beforeEach(() => {
    vi.mocked(check).mockReset().mockResolvedValue(null);
    vi.mocked(api.installUpdate).mockReset().mockResolvedValue(null);
  });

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
    vi.mocked(api.updatesManagedBy).mockResolvedValueOnce("the AUR");
    render(
      <UpdateProvider>
        <Probe />
      </UpdateProvider>,
    );
    await waitFor(() => expect(screen.getByText("managed the AUR")).toBeTruthy());
    expect(check).not.toHaveBeenCalled();
  });

  it("shows download, then installs", async () => {
    // The core tells each step, then restarts once installed.
    let tell: (step: UpdateStep) => void = () => {};
    let finish: (version: string | null) => void = () => {};
    vi.mocked(api.installUpdate).mockImplementationOnce((onStep) => {
      tell = onStep;
      return new Promise((resolve) => (finish = resolve));
    });
    await installOffered();
    await waitFor(() => expect(api.installUpdate).toHaveBeenCalledOnce());
    expect(screen.getByText("installing")).toBeTruthy();
    act(() => tell({ step: "downloading", percent: 42 }));
    expect(screen.getByText("42 % in")).toBeTruthy();
    act(() => tell({ step: "installing" }));
    expect(screen.queryByText(/% in/)).toBeNull();
    // The core found a newer version than the page did.
    await act(async () => finish("0.9.1"));
    expect(screen.getByText("installing")).toBeTruthy();
    expect(screen.getByText("version 0.9.1")).toBeTruthy();
    expect(screen.getByText("unpacked")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    // Until the restart nothing installs again.
    fireEvent.click(screen.getByRole("button", { name: "Install" }));
    expect(api.installUpdate).toHaveBeenCalledOnce();
  });

  it("says a restart that never came", async () => {
    // The core installed the version, and the quit for its restart never ended.
    let finish: (version: string | null) => void = () => {};
    vi.mocked(api.installUpdate).mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
    await installOffered();
    await waitFor(() => expect(api.installUpdate).toHaveBeenCalledOnce());
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await act(async () => finish("0.9.1"));
      act(() => vi.advanceTimersByTime(UPDATE_RESTART_WAIT_MS - 1));
      expect(screen.getByText("installing")).toBeTruthy();
      act(() => vi.advanceTimersByTime(1));
      expect(screen.getByText("installed")).toBeTruthy();
      expect(screen.getByText("version 0.9.1")).toBeTruthy();
      // The core holds its install until the process ends, so none goes again.
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      expect(api.installUpdate).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });

  it("says a failed install", async () => {
    let tell: (step: UpdateStep) => void = () => {};
    vi.mocked(api.installUpdate).mockImplementationOnce(async (onStep) => {
      tell = onStep;
      onStep({ step: "downloading", percent: 7 });
      throw { kind: "offline", message: "the download broke off" };
    });
    await installOffered();
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", "The download broke off");
    expect(screen.getByText("failed")).toBeTruthy();
    expect(screen.queryByText(/% in/)).toBeNull();
    // A step that comes after the answer changes nothing.
    act(() => tell({ step: "downloading", percent: 8 }));
    expect(screen.queryByText(/% in/)).toBeNull();
  });

  it("finds nothing newer to install", async () => {
    // Another check took the update away meanwhile.
    await installOffered();
    await waitFor(() => expect(screen.getByText("current")).toBeTruthy());
    expect(api.installUpdate).toHaveBeenCalledOnce();
  });
});
