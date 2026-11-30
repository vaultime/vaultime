// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsContext } from "@/features/settings/settings-context";
import {
  checkCloudServer,
  clearCloudBackupKeySecure,
  clearCloudSessionSecure,
  cloudRequest,
  isDevelopmentBuild,
  loadCloudSessionSecure,
  mergeDueCloudBackups,
  sealPcName,
  uploadRemoteBackup,
} from "@/lib/tauri";
import type { CloudServerInfo } from "@/lib/types";
import { useCloudSession, type CloudSessionContextValue } from "./cloud-context";
import { CloudSessionProvider } from "./CloudSessionProvider";
import { ServerForm } from "./ServerForm";
import { fakeSettings } from "@/test/settings";

vi.mock("@tauri-apps/plugin-log", () => ({ info: vi.fn(async () => {}), warn: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@/lib/tauri", () => ({
  checkCloudServer: vi.fn(),
  clearCloudBackupKeySecure: vi.fn(async () => true),
  clearCloudSessionSecure: vi.fn(async () => true),
  cloudRequest: vi.fn(),
  getAppVersion: vi.fn(async () => "0.5.0"),
  getPlatform: vi.fn(async () => "linux"),
  getBackupDeviceId: vi.fn(async () => "this-pc"),
  isDevelopmentBuild: vi.fn(async () => false),
  mergeDueCloudBackups: vi.fn(async () => []),
  hasCloudBackupKeySecure: vi.fn(async () => true),
  loadCloudSessionSecure: vi.fn(),
  openPcNames: vi.fn(async (_account: string, sealed: (string | null)[]) =>
    sealed.map((each) => (each === SEALED_DESK ? "Desk" : null)),
  ),
  restoreRemoteBackup: vi.fn(),
  sealPcName: vi.fn(async () => SEALED_DESK),
  storeCloudBackupKeySecure: vi.fn(async () => true),
  storeCloudSessionSecure: vi.fn(async () => true),
  uploadRemoteBackup: vi.fn(),
}));

/** This PC's name, Desk, as its backup key seals it. */
const SEALED_DESK = "5ea1ed";

const SESSION = JSON.stringify({
  access_token: "access",
  refresh_token: "refresh",
  expires_at: "2099-01-01T00:00:00.000Z",
  refresh_expires_at: "2099-01-01T00:00:00.000Z",
  user: { id: "account-1", email: "player@example.com" },
  server: "https://vaultime.example.com",
});

/** The provider on a PC from before the cloud switch, whose settings hold none. */
function start(values: Record<string, string> = {}, read = true) {
  const save = vi.fn(async () => {});
  render(
    <SettingsContext.Provider value={fakeSettings(values, { read, store: save })}>
      <CloudSessionProvider>
        <span />
      </CloudSessionProvider>
    </SettingsContext.Provider>,
  );
  return save;
}

const HOUR_MS = 60 * 60 * 1000;

/** A complete backup of `pc`, uploaded `hoursAgo`. */
function backupOf(pc: string, hoursAgo: number) {
  return {
    id: `${pc}-${hoursAgo}`,
    label: null,
    storage_key: "key",
    checksum: "sum",
    size_bytes: 1,
    backup_created_at: new Date(Date.now() - hoursAgo * HOUR_MS).toISOString(),
    uploaded_at: new Date(Date.now() - hoursAgo * HOUR_MS).toISOString(),
    status: "complete",
    client_device_id: null,
    metadata_json: { source_device_id: pc },
  };
}

/** A server that lists `backups`, renews the session and registers any PC. */
function server(backups: unknown[]) {
  return async (_server: string, _method: string, path: string) => {
    const body =
      path === "/v1/backups"
        ? backups
        : path === "/v1/auth/refresh"
          ? JSON.parse(SESSION)
          : { id: "device", client_device_id: "client", device_name: "PC", platform: "windows", app_version: "0.5.0" };
    return { kind: "answer" as const, status: 200, body };
  };
}

describe("the daily cloud backup", () => {
  beforeEach(() => {
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(SESSION);
    vi.mocked(uploadRemoteBackup).mockReset();
    vi.mocked(mergeDueCloudBackups).mockClear();
  });

  it("uploads when this PC's newest backup is a day old, whatever another PC uploaded", async () => {
    vi.mocked(cloudRequest).mockImplementation(server([backupOf("laptop", 1), backupOf("this-pc", 30)]));
    start({ cloud_backup: "true" });
    await waitFor(() => expect(uploadRemoteBackup).toHaveBeenCalled());
  });

  it("waits while this PC uploaded within the day, and merges what is due", async () => {
    vi.mocked(cloudRequest).mockImplementation(server([backupOf("laptop", 30), backupOf("this-pc", 2)]));
    start({ cloud_backup: "true" });
    await waitFor(() => expect(mergeDueCloudBackups).toHaveBeenCalled());
    expect(uploadRemoteBackup).not.toHaveBeenCalled();
  });
});

describe("the server of the Cloud page", () => {
  const first: CloudServerInfo = { address: "https://first.example.com", signups_open: true, signup_code_required: false };
  const second: CloudServerInfo = { address: "https://second.example.com", signups_open: true, signup_code_required: false };

  /** A signed out PC that connected to `first` before. */
  function startSignedOut() {
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(null);
    const save = vi.fn(async () => {});
    render(
      <SettingsContext.Provider value={fakeSettings({ cloud_backup: "true", cloud_server: first.address }, { store: save })}>
        <CloudSessionProvider>
          <ServerForm />
        </CloudSessionProvider>
      </SettingsContext.Provider>,
    );
    return save;
  }

  function connectTo(address: string) {
    fireEvent.change(screen.getByLabelText("Server address"), { target: { value: address } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
  }

  beforeEach(() => {
    vi.mocked(checkCloudServer).mockReset();
  });

  it("brings back the last server once, so Change stays on the address field", async () => {
    vi.mocked(checkCloudServer).mockResolvedValue(first);
    startSignedOut();
    fireEvent.click(await screen.findByRole("button", { name: "Change" }));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.getByLabelText("Server address")).toBeTruthy();
    expect(checkCloudServer).toHaveBeenCalledTimes(1);
  });

  it("keeps the newer server when an older check answers late", async () => {
    let answerFirst: (info: CloudServerInfo) => void = () => {};
    vi.mocked(checkCloudServer).mockImplementation((address) =>
      address === first.address ? new Promise((resolve) => (answerFirst = resolve)) : Promise.resolve(second),
    );
    const save = startSignedOut();
    await waitFor(() => expect(checkCloudServer).toHaveBeenCalledWith(first.address));
    connectTo("second.example.com");
    expect(await screen.findByText("second.example.com")).toBeTruthy();
    answerFirst(first);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.queryByText("first.example.com")).toBeNull();
    expect(save).not.toHaveBeenCalledWith("cloud_server", first.address);
  });

  it("checks the server again when it refuses a sign-up, so a code it asks for since shows", async () => {
    vi.mocked(checkCloudServer)
      .mockResolvedValueOnce(first)
      .mockResolvedValueOnce({ ...first, signup_code_required: true });
    vi.mocked(cloudRequest).mockResolvedValue({
      kind: "answer",
      status: 403,
      body: { error: { code: "forbidden", message: "this server needs a sign-up code" } },
    });
    function SignUp() {
      const { signUp } = useCloudSession();
      const [error, setError] = useState("");
      return (
        <>
          <button onClick={() => signUp(first.address, "friend@example.com", "password", "passphrase").catch(setError)}>
            Sign up
          </button>
          {error && <p>Refused</p>}
        </>
      );
    }
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(null);
    render(
      <SettingsContext.Provider value={fakeSettings({ cloud_backup: "true", cloud_server: first.address })}>
        <CloudSessionProvider>
          <ServerForm />
          <SignUp />
        </CloudSessionProvider>
      </SettingsContext.Provider>,
    );
    expect(await screen.findByText("It takes new accounts.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sign up" }));
    expect(await screen.findByText("Refused")).toBeTruthy();
    expect(await screen.findByText("It takes new accounts with a sign-up code.")).toBeTruthy();
    expect(checkCloudServer).toHaveBeenCalledTimes(2);
  });
});

describe("deciding cloud backup on a PC from before the switch", () => {
  beforeEach(() => {
    vi.mocked(loadCloudSessionSecure).mockReset();
    // The server stays out of reach, a renewal fails without a word.
    vi.mocked(cloudRequest).mockResolvedValue({ kind: "unreachable" });
  });

  it("keeps it on while this PC is signed in", async () => {
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(SESSION);
    const save = start();
    await waitFor(() => expect(save).toHaveBeenCalledWith("cloud_backup", "true"));
  });

  it("forgets a sign-in to the hosted server, which names no server, with its backup key", async () => {
    const hosted = JSON.parse(SESSION) as Record<string, unknown>;
    delete hosted.server;
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(JSON.stringify(hosted));
    vi.mocked(clearCloudSessionSecure).mockClear();
    vi.mocked(clearCloudBackupKeySecure).mockClear();
    const save = start();
    await waitFor(() => expect(save).toHaveBeenCalledWith("cloud_backup", "false"));
    expect(clearCloudSessionSecure).toHaveBeenCalled();
    expect(clearCloudBackupKeySecure).toHaveBeenCalledWith("account-1");
  });

  it("turns it off when the keyring holds no sign-in", async () => {
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(null);
    const save = start();
    await waitFor(() => expect(save).toHaveBeenCalledWith("cloud_backup", "false"));
  });

  it("decides nothing while the keyring cannot be read", async () => {
    vi.mocked(loadCloudSessionSecure).mockRejectedValue(new Error("the keyring is locked"));
    const save = start();
    await waitFor(() => expect(loadCloudSessionSecure).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(save).not.toHaveBeenCalled();
  });

  it("decides nothing when the settings could not be read", async () => {
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(null);
    const save = start({}, false);
    await waitFor(() => expect(loadCloudSessionSecure).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(save).not.toHaveBeenCalled();
  });

  it("decides nothing in a development build, whose keyring holds a sign-in of its own", async () => {
    vi.mocked(isDevelopmentBuild).mockResolvedValueOnce(true);
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(null);
    const save = start();
    await waitFor(() => expect(loadCloudSessionSecure).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(save).not.toHaveBeenCalled();
  });

  it("never reads the keyring while it is off", async () => {
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(SESSION);
    const save = start({ cloud_backup: "false" });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(loadCloudSessionSecure).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
  });
});

describe("the names of registered PCs", () => {
  function Names() {
    const { device, listDevices } = useCloudSession();
    const [listed, setListed] = useState("");
    return (
      <>
        <p>{device ? `Registered as ${device.device_name}` : "Not registered"}</p>
        <button
          type="button"
          onClick={() => void listDevices().then((devices) => setListed(devices.map((each) => each.device_name).join(", ")))}
        >
          List
        </button>
        <p>{listed}</p>
      </>
    );
  }

  it("registers this PC's name sealed and shows the names this PC's key opens", async () => {
    // Earlier tests register too, so only the calls of this one count.
    vi.mocked(cloudRequest).mockClear();
    vi.mocked(sealPcName).mockClear();
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(SESSION);
    const thisPc = { id: "desk", client_device_id: "client", device_name: "Vaultime Windows Desktop", platform: "windows", app_version: "0.7.0" };
    const others = { ...thisPc, id: "deck", device_name: "Vaultime Linux Desktop", platform: "linux", sealed_name: "0ther" };
    vi.mocked(cloudRequest).mockImplementation(async (_server, _method, path) => {
      const body =
        path === "/v1/auth/refresh"
          ? JSON.parse(SESSION)
          : path === "/v1/devices"
            ? [{ ...thisPc, sealed_name: SEALED_DESK }, others]
            : { ...thisPc, sealed_name: SEALED_DESK };
      return { kind: "answer" as const, status: 200, body };
    });
    render(
      <SettingsContext.Provider value={fakeSettings({ cloud_backup: "true", cloud_auto_backup_enabled: "false" })}>
        <CloudSessionProvider>
          <Names />
        </CloudSessionProvider>
      </SettingsContext.Provider>,
    );

    expect(await screen.findByText("Registered as Desk")).toBeTruthy();
    expect(sealPcName).toHaveBeenCalledWith("account-1");
    const registration = vi.mocked(cloudRequest).mock.calls.find(([, , path]) => path === "/v1/devices/register");
    // The plain label names the system the core runs on.
    expect(registration?.[3]).toMatchObject({
      device_name: "Vaultime Linux Desktop",
      platform: "linux",
      sealed_name: SEALED_DESK,
    });
    // Another PC's name that this PC's key does not open keeps its label.
    fireEvent.click(screen.getByRole("button", { name: "List" }));
    expect(await screen.findByText("Desk, Vaultime Linux Desktop")).toBeTruthy();
  });
});

describe("registering this PC", () => {
  const registrations = () => vi.mocked(cloudRequest).mock.calls.filter(([, , path]) => path === "/v1/devices/register");
  const desk = { id: "desk", client_device_id: "client", device_name: "Desk", platform: "linux", app_version: "0.7.0" };

  function Controls() {
    const { device, initializing, login, logout } = useCloudSession();
    return (
      <>
        <p>{initializing ? "Starting" : device ? `Registered as ${device.device_name}` : "No device"}</p>
        <button type="button" onClick={() => void logout()}>
          Sign out
        </button>
        <button type="button" onClick={() => void login("https://vaultime.example.com", "player@example.com", "secret")}>
          Sign in
        </button>
      </>
    );
  }

  function renderControls() {
    render(
      <SettingsContext.Provider value={fakeSettings({ cloud_backup: "true", cloud_auto_backup_enabled: "false" })}>
        <CloudSessionProvider>
          <Controls />
        </CloudSessionProvider>
      </SettingsContext.Provider>,
    );
  }

  beforeEach(() => {
    vi.mocked(cloudRequest).mockReset();
    vi.mocked(loadCloudSessionSecure).mockResolvedValue(SESSION);
  });

  it("happens once when signing in again after the server was out of reach at start", async () => {
    vi.mocked(cloudRequest).mockImplementation(async (_server, _method, path) =>
      path === "/v1/auth/refresh"
        ? { kind: "unreachable" as const }
        : { kind: "answer" as const, status: 200, body: path === "/v1/auth/login" ? JSON.parse(SESSION) : desk },
    );
    renderControls();
    expect(await screen.findByText("No device")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByText("Registered as Desk")).toBeTruthy();
    expect(registrations()).toHaveLength(1);
  });

  it("shows nothing of an answer that comes after signing out", async () => {
    let answer: (reply: Awaited<ReturnType<typeof cloudRequest>>) => void = () => {};
    vi.mocked(cloudRequest).mockImplementation((_server, _method, path) =>
      path === "/v1/devices/register"
        ? new Promise((resolve) => {
            answer = resolve;
          })
        : Promise.resolve({ kind: "answer" as const, status: 200, body: JSON.parse(SESSION) }),
    );
    renderControls();
    await waitFor(() => expect(registrations()).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    await act(async () => answer({ kind: "answer", status: 200, body: desk }));
    expect(screen.getByText("No device")).toBeTruthy();
  });
});

describe("its value", () => {
  it("stays the same until something changes, and its calls stay the same after", async () => {
    const seen: CloudSessionContextValue[] = [];
    function Watch() {
      seen.push(useCloudSession());
      return null;
    }
    // Turned off, nothing starts and nothing changes by itself.
    const settings = fakeSettings({ cloud_backup: "false" });
    const tree = () => (
      <SettingsContext.Provider value={settings}>
        <CloudSessionProvider>
          <Watch />
        </CloudSessionProvider>
      </SettingsContext.Provider>
    );
    const { rerender } = render(tree());
    rerender(tree());
    const first = seen[0];
    expect(seen.length).toBeGreaterThan(1);
    expect(seen.at(-1)).toBe(first);

    // Forgetting a server this PC does not have changes nothing.
    act(() => first.forgetServer());
    expect(seen.at(-1)).toBe(first);

    await act(async () => first.setAutoBackup(false));
    const changed = seen.at(-1)!;
    expect(changed).not.toBe(first);
    expect(changed.login).toBe(first.login);
    expect(changed.listBackups).toBe(first.listBackups);
  });
});
