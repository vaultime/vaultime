// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsContext } from "@/features/settings/settings-context";
import {
  allowServer,
  checkCloudServer,
  cloudAccount,
  cloudBackUpIfDue,
  cloudClaimLink,
  cloudJoinLink,
  cloudMergeDue,
  mayReachServer,
  openAppSettings,
} from "@/lib/tauri";
import type { CloudAccount } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { useCloudSession } from "./cloud-context";
import { CloudSessionProvider } from "./CloudSessionProvider";
import { HomeNetworkNotice } from "./HomeNetworkNotice";
import { ServerForm } from "./ServerForm";
import { fakeSettings } from "@/test/settings";

vi.mock("@/lib/platform", async (original) => ({ ...(await original<typeof import("@/lib/platform")>()), PHONE: true }));
vi.mock("@tauri-apps/plugin-log", () => ({ info: vi.fn(async () => {}), warn: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@/lib/tauri", () => ({
  allowServer: vi.fn(),
  checkCloudServer: vi.fn(),
  cloudAccount: vi.fn(),
  cloudBackUpIfDue: vi.fn(async () => null),
  cloudClaimLink: vi.fn(),
  cloudJoinLink: vi.fn(),
  cloudMergeDue: vi.fn(async () => []),
  cloudOldAccount: vi.fn(async () => null),
  cloudPending: vi.fn(async () => null),
  cloudFinishQuietly: vi.fn(async () => null),
  isDevelopmentBuild: vi.fn(async () => false),
  mayReachServer: vi.fn(),
  openAppSettings: vi.fn(async () => {}),
}));

const HOME: CloudAccount = { server: "https://192.168.1.20", username: "player", account_id: "account-1" };

function start(children: React.ReactNode) {
  render(
    <SettingsContext.Provider value={fakeSettings({ cloud_backup: "true" })}>
      <CloudSessionProvider>{children}</CloudSessionProvider>
    </SettingsContext.Provider>,
  );
}

beforeEach(() => {
  vi.mocked(allowServer).mockReset();
  vi.mocked(mayReachServer).mockReset();
  vi.mocked(checkCloudServer).mockReset();
  vi.mocked(cloudBackUpIfDue).mockClear();
  vi.mocked(cloudMergeDue).mockClear();
});

/** Joins by code and claims the sign-in, as the dialog of the Cloud page does. */
function Joiner({ heard }: { heard: string[] }) {
  const { account, claimLink, joinLink } = useCloudSession();
  const said = (result: string) => heard.push(result);
  return (
    <>
      <button onClick={() => void joinLink(HOME.server).then(said, (error: unknown) => said(describeError(error)))}>
        Join
      </button>
      <button onClick={() => void claimLink().then(said)}>Claim</button>
      <p>{account ? `Signed in as ${account.username}` : "Signed out"}</p>
    </>
  );
}

describe("a phone and its server at home", () => {
  it("joins only once server allowed", async () => {
    // The phone reads the account it joined after the claim.
    vi.mocked(cloudAccount).mockResolvedValueOnce(null).mockResolvedValue(HOME);
    vi.mocked(allowServer).mockResolvedValueOnce(false).mockResolvedValue(true);
    vi.mocked(cloudJoinLink).mockResolvedValue("482915");
    vi.mocked(cloudClaimLink).mockResolvedValue("joined");
    const heard: string[] = [];
    start(<Joiner heard={heard} />);
    await screen.findByText("Signed out");

    fireEvent.click(screen.getByRole("button", { name: "Join" }));
    await waitFor(() => expect(heard).toHaveLength(1));
    expect(heard[0]).toMatch(/Nearby devices/);
    expect(cloudJoinLink).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Join" }));
    await waitFor(() => expect(heard).toHaveLength(2));
    expect(heard[1]).toBe("482915");
    expect(allowServer).toHaveBeenLastCalledWith(HOME.server);

    fireEvent.click(screen.getByRole("button", { name: "Claim" }));
    expect(await screen.findByText("Signed in as player")).toBeTruthy();
    expect(heard[2]).toBe("joined");
  });

  it("asks on Connect first", async () => {
    // A refusal offers Android's settings, and the server is never checked.
    vi.mocked(cloudAccount).mockResolvedValue(null);
    vi.mocked(allowServer).mockResolvedValue(false);
    start(<ServerForm />);
    fireEvent.change(await screen.findByLabelText("Server address"), { target: { value: "192.168.1.20" } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(allowServer).toHaveBeenCalledWith("192.168.1.20");
    expect(checkCloudServer).not.toHaveBeenCalled();
    expect(openAppSettings).toHaveBeenCalled();
  });

  it("asks for a new code", async () => {
    const fingerprint = Array.from({ length: 32 }, () => "AB").join(":");
    vi.mocked(cloudAccount).mockResolvedValue(null);
    vi.mocked(allowServer).mockResolvedValue(true);
    vi.mocked(checkCloudServer).mockRejectedValue({
      kind: "untrusted_certificate",
      message: "This server answers with another certificate.",
      fingerprint,
      changed: true,
    });
    start(<ServerForm />);
    fireEvent.change(await screen.findByLabelText("Server address"), { target: { value: "192.168.1.20" } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    expect(await screen.findByText(/scan a new code from your computer/)).toBeTruthy();
  });

  it("syncs once player allows", async () => {
    // The phone stays signed in meanwhile and neither backs up nor merges.
    vi.mocked(cloudAccount).mockResolvedValue(HOME);
    vi.mocked(mayReachServer).mockResolvedValue(false);
    vi.mocked(allowServer).mockResolvedValue(true);
    start(<HomeNetworkNotice />);
    const allow = await screen.findByRole("button", { name: "Allow" });
    expect(mayReachServer).toHaveBeenCalledWith(HOME.server);
    expect(cloudBackUpIfDue).not.toHaveBeenCalled();
    expect(cloudMergeDue).not.toHaveBeenCalled();

    vi.mocked(mayReachServer).mockResolvedValue(true);
    fireEvent.click(allow);
    await waitFor(() => expect(cloudMergeDue).toHaveBeenCalled());
    expect(cloudBackUpIfDue).toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Allow" })).toBeNull();
  });

  it("refused keeps pointing to settings", async () => {
    // Android asks no more once refused, so Allow does not come back.
    vi.mocked(cloudAccount).mockResolvedValue(HOME);
    vi.mocked(mayReachServer).mockResolvedValue(false);
    vi.mocked(allowServer).mockResolvedValue(false);
    start(<HomeNetworkNotice />);
    fireEvent.click(await screen.findByRole("button", { name: "Allow" }));
    await screen.findByRole("button", { name: "Open settings" });

    // Back in front, Vaultime checks again without asking.
    const checks = vi.mocked(mayReachServer).mock.calls.length;
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await waitFor(() => expect(mayReachServer).toHaveBeenCalledTimes(checks + 1));
    expect(screen.getByRole("button", { name: "Open settings" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Allow" })).toBeNull();
  });
});

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}
