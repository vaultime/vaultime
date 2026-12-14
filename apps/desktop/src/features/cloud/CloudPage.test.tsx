// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { getThisPc } from "@/lib/tauri";
import type {
  CloudAccount,
  CloudBackupRecord,
  CloudBackupRestoreResult,
  CloudDevice,
  OldAccount,
  ThisPc,
} from "@/lib/types";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { CloudPage } from "./CloudPage";
import { loadCachedBackups } from "./backups";
import { fakeSettings } from "@/test/settings";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({ getThisPc: vi.fn() }));

const ACCOUNT: CloudAccount = { server: "https://vaultime.example.com", username: "player", account_id: "account-1" };

/** A backup on the server, made on `source` or on a PC it does not name. */
function cloudBackup(source: string | null): CloudBackupRecord {
  return {
    id: "backup-1",
    label: "Before the reinstall",
    storage_key: "key",
    checksum: "checksum",
    size_bytes: 1_000,
    backup_created_at: "2026-10-18T10:00:00.000Z",
    uploaded_at: "2026-10-18T10:00:00.000Z",
    status: "complete",
    client_device_id: null,
    metadata_json: source
      ? ({ source_device_id: source, games_count: 7, sessions_count: 38 } as CloudBackupRecord["metadata_json"])
      : null,
  };
}

function restored(continuesAs: { device_id: string; name: string | null } | null): CloudBackupRestoreResult {
  return {
    backup: cloudBackup("laptop"),
    restored_summary: {
      created_at: "2026-10-18T10:00:00.000Z",
      source_device_id: "laptop",
      overall_checksum: "checksum",
      games_count: 7,
      sessions_count: 38,
      assets_count: 7,
      asset_file_count: 7,
      continues_as: continuesAs,
    },
  };
}

/** The Cloud page of a signed in PC whose server holds `backup`, with `change` to the cloud. */
function renderPage(
  backup: CloudBackupRecord,
  result: CloudBackupRestoreResult,
  change: Partial<CloudSessionContextValue> = {},
) {
  const refresh = vi.fn(async () => {});
  const restoreRemoteBackup = vi.fn(async () => result);
  const cloud = {
    enabled: true,
    server: null,
    connectServer: vi.fn(),
    forgetServer: vi.fn(),
    reconnectServer: vi.fn(),
    initializing: false,
    account: ACCOUNT,
    oldAccount: null,
    pending: null,
    finish: vi.fn(),
    writerMoved: null,
    homeNetwork: null,
    autoBackup: true,
    autoBackupError: null,
    autoMergeError: null,
    setAutoBackup: vi.fn(),
    listBackups: vi.fn(async () => [backup]),
    listDevices: vi.fn(async () => []),
    removeDevice: vi.fn(async () => {}),
    getStorage: vi.fn(async () => ({ backup_bytes: 0, artwork_bytes: 0, limit_bytes: 1, cleanup_failing_secs: null })),
    restoreRemoteBackup,
    ...change,
  } as unknown as CloudSessionContextValue;
  const library = { refresh, thisDeviceId: "this-pc" } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  const page = (value: CloudSessionContextValue) => (
    <SettingsContext.Provider value={fakeSettings()}>
      <LibraryContext.Provider value={library}>
        <CloudSessionContext.Provider value={value}>
          <CloudPage />
        </CloudSessionContext.Provider>
      </LibraryContext.Provider>
    </SettingsContext.Provider>
  );
  const view = render(page(cloud));
  /** Shows the page again with `more` changed in the cloud. */
  const update = (more: Partial<CloudSessionContextValue>) => view.rerender(page({ ...cloud, ...more }));
  return { refresh, restoreRemoteBackup, update };
}

function thisPc(fresh: boolean): ThisPc {
  return { device_id: "this-pc", name: "Desk", fresh, ledger: {} as ThisPc["ledger"], key: "ready", copied_from: null, copy_backup: null };
}

/** Opens the restore dialog of the only backup and confirms it. Returns the dialog's text. */
async function restoreTheBackup(): Promise<string> {
  fireEvent.click(await screen.findByRole("button", { name: "Restore" }));
  const dialog = await screen.findByRole("dialog");
  const replace = within(dialog).getByRole<HTMLButtonElement>("button", { name: /Replace with this backup/ });
  await waitFor(() => expect(replace.disabled).toBe(false));
  const text = dialog.textContent ?? "";
  fireEvent.click(replace);
  return text;
}

describe("restoring a cloud backup", () => {
  beforeEach(() => {
    vi.mocked(getThisPc).mockReset();
    window.localStorage.clear();
  });

  it("fresh install takes over PC", async () => {
    // The install continues as the PC that made the backup.
    vi.mocked(getThisPc).mockResolvedValue(thisPc(true));
    const { refresh, restoreRemoteBackup } = renderPage(
      cloudBackup("laptop"),
      restored({ device_id: "laptop", name: "Laptop" }),
    );

    const dialog = await restoreTheBackup();
    expect(dialog).toContain("set up again");
    await screen.findByText("Cloud backup restored. This PC continues as Laptop.");
    expect(restoreRemoteBackup).toHaveBeenCalledWith("backup-1", true);
    expect(refresh).toHaveBeenCalled();
  });

  it("never takes over with history", async () => {
    // This PC is no fresh install, as it holds play of its own.
    vi.mocked(getThisPc).mockResolvedValue(thisPc(false));
    const { refresh, restoreRemoteBackup } = renderPage(cloudBackup("laptop"), restored(null));

    expect(await restoreTheBackup()).not.toContain("set up again");
    await screen.findByText("Cloud backup restored.");
    expect(restoreRemoteBackup).toHaveBeenCalledWith("backup-1", false);
    expect(refresh).toHaveBeenCalled();
  });

  it("unnamed backup never takes over", async () => {
    // A fresh install, but the backup names no PC to continue as.
    vi.mocked(getThisPc).mockResolvedValue(thisPc(true));
    const unnamed = renderPage(cloudBackup(null), restored(null));
    expect(await restoreTheBackup()).not.toContain("set up again");
    await waitFor(() => expect(unnamed.restoreRemoteBackup).toHaveBeenCalledWith("backup-1", false));
  });

  it("unchecked PC never takes over", async () => {
    // Reading this PC fails, as when the database is locked.
    vi.mocked(getThisPc).mockRejectedValue(new Error("the database is locked"));
    const { restoreRemoteBackup } = renderPage(cloudBackup("laptop"), restored(null));
    expect(await restoreTheBackup()).not.toContain("set up again");
    await waitFor(() => expect(restoreRemoteBackup).toHaveBeenCalledWith("backup-1", false));
  });

  it("shows a failure in its dialog", async () => {
    vi.mocked(getThisPc).mockResolvedValue(thisPc(false));
    const restoreRemoteBackup = vi.fn().mockRejectedValue(new Error("the download does not match its checksum"));
    renderPage(cloudBackup("laptop"), restored(null), { restoreRemoteBackup });
    await restoreTheBackup();

    const dialog = screen.getByRole("dialog");
    expect(await within(dialog).findByText("The download does not match its checksum")).toBeTruthy();
    // Closed, the page leaves it out, and opened again, the dialog starts without it.
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByText("The download does not match its checksum")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Restore" }));
    expect(within(await screen.findByRole("dialog")).queryByText("The download does not match its checksum")).toBeNull();
  });

  it("shows a failure after a close on the page", async () => {
    // The player closed the dialog while the restore still ran.
    vi.mocked(getThisPc).mockResolvedValue(thisPc(false));
    let fail: (error: Error) => void = () => {};
    const restoreRemoteBackup = vi.fn().mockReturnValueOnce(new Promise((_, reject) => (fail = reject)));
    renderPage(cloudBackup("laptop"), restored(null), { restoreRemoteBackup });
    await restoreTheBackup();
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await act(async () => fail(new Error("the cloud server is not reachable")));
    expect(screen.getByText("The cloud server is not reachable")).toBeTruthy();
  });
});

describe("the account on the Cloud page", () => {
  it("takes back this PC", async () => {
    // Another Vaultime install now backs up as this PC.
    const reclaimPc = vi.fn(async () => {});
    renderPage(cloudBackup("this-pc"), restored(null), {
      writerMoved: "Another Vaultime now backs up as this PC.",
      reclaimPc,
    });
    fireEvent.click(await screen.findByRole("button", { name: "This is the PC I use" }));
    expect(await screen.findByText("This PC backs up as itself again.")).toBeTruthy();
    expect(reclaimPc).toHaveBeenCalledOnce();
  });

  it("new recovery key needs password", async () => {
    const newRecoveryKey = vi.fn(async () => {});
    renderPage(cloudBackup("this-pc"), restored(null), { newRecoveryKey });
    fireEvent.click(await screen.findByRole("button", { name: "New recovery key" }));
    fireEvent.click(await screen.findByRole("button", { name: "Make a new key" }));
    expect(await screen.findByText("Enter your password.")).toBeTruthy();
    expect(newRecoveryKey).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Password"), { target: { value: "my password" } });
    fireEvent.click(screen.getByRole("button", { name: "Make a new key" }));
    await waitFor(() => expect(newRecoveryKey).toHaveBeenCalledWith("my password"));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Make a new key" })).toBeNull());
  });

  it("deletes the account with the password", async () => {
    const deleteAccount = vi.fn(async () => {});
    renderPage(cloudBackup("this-pc"), restored(null), { deleteAccount });
    fireEvent.click(await screen.findByRole("button", { name: "Delete account" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain("every backup on it for good");
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete account" }));
    expect(await screen.findByText("Enter your password.")).toBeTruthy();
    expect(deleteAccount).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Password"), { target: { value: "my password" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete account" }));
    await waitFor(() => expect(deleteAccount).toHaveBeenCalledWith("my password"));
    expect(await screen.findByText("Your account is deleted, and this PC is signed out of cloud backup.")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  const oldAccount: OldAccount = { server: "https://vaultime.example.com", username: "player@example.com", has_backup_key: false };

  it("moves account of 0.7", async () => {
    // It takes the old password, a new one and the old backup passphrase.
    const moveOldAccount = vi.fn(async () => {});
    renderPage(cloudBackup("this-pc"), restored(null), { account: null, oldAccount, moveOldAccount });
    expect(screen.queryByText("Your server")).toBeNull();
    const password = "four words in a row";
    fireEvent.click(screen.getByRole("button", { name: "Move the account" }));
    expect(await screen.findByText("Enter your old password.")).toBeTruthy();
    expect(moveOldAccount).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Old password"), { target: { value: "my old password" } });
    fireEvent.change(screen.getByLabelText("New password"), { target: { value: password } });
    fireEvent.change(screen.getByLabelText("New password again"), { target: { value: password } });
    fireEvent.change(screen.getByLabelText("Backup passphrase"), { target: { value: " my old passphrase " } });
    fireEvent.click(screen.getByRole("button", { name: "Move the account" }));
    await waitFor(() => expect(moveOldAccount).toHaveBeenCalledWith("my old password", password, "my old passphrase"));
    expect(await screen.findByText("Signed in as player@example.com.")).toBeTruthy();
  });

  it("finishes a lost step", async () => {
    // The forms wait while a sign-up is not finished, which may also be left.
    const finish = vi.fn(async () => {});
    const signOut = vi.fn(async () => {});
    const pending = { step: "sign_up", server: "https://vaultime.example.com", username: "anna" } as const;
    renderPage(cloudBackup("this-pc"), restored(null), { account: null, pending, finish, signOut });
    expect(screen.getByText(/Creating the account anna on vaultime.example.com is not finished/)).toBeTruthy();
    expect(screen.queryByText("Your server")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Finish" }));
    expect(await screen.findByText("Finished.")).toBeTruthy();
    expect(finish).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Leave" }));
    await waitFor(() => expect(signOut).toHaveBeenCalledOnce());
  });

  it("warns before 0.7 sign-out", async () => {
    // The player hears what the sign-out forgets and may keep the account.
    const signOut = vi.fn(async () => {});
    renderPage(cloudBackup("this-pc"), restored(null), { account: null, oldAccount, signOut });
    fireEvent.click(screen.getByRole("button", { name: "Sign out instead" }));
    expect(screen.getByText(/forgets the sign-in of the older Vaultime/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Keep it" }));
    expect(signOut).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Sign out instead" }));
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    expect(await screen.findByText("Signed out of cloud backup.")).toBeTruthy();
    expect(signOut).toHaveBeenCalledOnce();
  });

  it("cached backups only when offline", async () => {
    // A server that ended the sign-in shows no cached list.
    window.localStorage.clear();
    const listBackups = vi
      .fn()
      .mockResolvedValueOnce([cloudBackup("this-pc")])
      .mockRejectedValueOnce({ kind: "signed_out", message: "sign in again." })
      .mockRejectedValueOnce({ kind: "offline", message: "the server is out of reach." });
    renderPage(cloudBackup("this-pc"), restored(null), { listBackups });
    expect(await screen.findByText("Before the reinstall")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect(await screen.findByText("Sign in again.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect(await screen.findByText(/not reachable. Showing the cloud backups it listed last time/)).toBeTruthy();
  });

  it("rereads once home server reachable", async () => {
    // A phone reaches a server at home once the player allows Nearby devices.
    const refused = new Error("Android keeps Vaultime from your server at home until you allow Nearby devices for it.");
    const listBackups = vi.fn().mockRejectedValueOnce(refused).mockResolvedValue([cloudBackup("this-pc")]);
    const desk: CloudDevice = {
      this_device: true,
      id: "desk",
      client_device_id: "this-pc",
      device_name: "Desk",
      platform: "windows",
      app_version: "0.8.0",
      registered_at: "2026-10-01T10:00:00.000Z",
      last_seen_at: "2026-10-19T10:00:00.000Z",
    };
    const listDevices = vi.fn().mockRejectedValueOnce(refused).mockResolvedValue([desk]);
    const { update } = renderPage(cloudBackup("this-pc"), restored(null), { listBackups, listDevices });
    expect(await screen.findByText(refused.message)).toBeTruthy();
    expect(screen.queryByText("No backups on the server yet.")).toBeNull();

    update({ homeNetwork: "ask" });
    expect(listBackups).toHaveBeenCalledOnce();
    update({ homeNetwork: null });
    expect(await screen.findByText("Before the reinstall")).toBeTruthy();
    expect(await screen.findByText("Your devices")).toBeTruthy();
    expect(screen.queryByText(refused.message)).toBeNull();
  });

  it("drops list of previous account", async () => {
    // That list answers only after the page shows another account.
    let answer: (backups: CloudBackupRecord[]) => void = () => {};
    const late = vi.fn(() => new Promise<CloudBackupRecord[]>((resolve) => (answer = resolve)));
    const { update } = renderPage(cloudBackup("this-pc"), restored(null), { listBackups: late });
    await waitFor(() => expect(late).toHaveBeenCalledOnce());

    update({ account: { ...ACCOUNT, account_id: "account-2" }, listBackups: vi.fn(async () => []) });
    expect(await screen.findByText("No backups on the server yet.")).toBeTruthy();
    await act(async () => answer([cloudBackup("this-pc")]));
    expect(screen.queryByText("Before the reinstall")).toBeNull();
  });

  it("keeps newer list over older", async () => {
    // The older list answers only after Back up now read a newer one.
    let answer: (backups: CloudBackupRecord[]) => void = () => {};
    const uploaded = { ...cloudBackup("this-pc"), id: "backup-2", label: "Just now" };
    const listBackups = vi
      .fn()
      .mockReturnValueOnce(new Promise<CloudBackupRecord[]>((resolve) => (answer = resolve)))
      .mockResolvedValue([uploaded]);
    const uploadRemoteBackup = vi
      .fn()
      .mockResolvedValue({ backup: uploaded, payload_summary: { games_count: 7, sessions_count: 38 } });
    renderPage(cloudBackup("this-pc"), restored(null), { listBackups, uploadRemoteBackup });
    fireEvent.click(screen.getByRole("button", { name: "Back up now" }));
    await waitFor(() => expect(listBackups).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("Just now")).toBeTruthy();

    await act(async () => answer([]));
    expect(screen.getByText("Just now")).toBeTruthy();
  });

  it("ignores upload of previous account", async () => {
    // The upload answers only after the page shows another account.
    window.localStorage.clear();
    let upload: (result: unknown) => void = () => {};
    const uploadRemoteBackup = vi.fn().mockReturnValueOnce(new Promise((resolve) => (upload = resolve)));
    const { update } = renderPage(cloudBackup("this-pc"), restored(null), { uploadRemoteBackup });
    expect(await screen.findByText("Before the reinstall")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Back up now" }));
    await waitFor(() => expect(uploadRemoteBackup).toHaveBeenCalledOnce());

    update({ account: { ...ACCOUNT, account_id: "account-2" }, listBackups: vi.fn(async () => []) });
    expect(await screen.findByText("No backups on the server yet.")).toBeTruthy();
    const uploaded = { ...cloudBackup("this-pc"), id: "backup-2", label: "Just now" };
    await act(async () => upload({ backup: uploaded, payload_summary: { games_count: 7, sessions_count: 38 } }));
    expect(screen.queryByText("Just now")).toBeNull();
    expect(screen.queryByText("Loading backups")).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Reload" }).disabled).toBe(false);
    expect(loadCachedBackups("account-1")?.map((backup) => backup.id)).toEqual(["backup-1"]);
  });
});

describe("the list of cloud backups", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("reads again after automatic backup", async () => {
    // The automatic backup goes up while the page is open.
    const listBackups = vi.fn(async () => [cloudBackup("this-pc")]);
    const { update } = renderPage(cloudBackup("this-pc"), restored(null), { listBackups, autoUploads: 0 });
    await waitFor(() => expect(listBackups).toHaveBeenCalledOnce());
    update({ autoUploads: 1 });
    await waitFor(() => expect(listBackups).toHaveBeenCalledTimes(2));
  });

  it("words an upload of one each", async () => {
    const uploadRemoteBackup = vi
      .fn()
      .mockResolvedValue({ backup: cloudBackup("this-pc"), payload_summary: { games_count: 1, sessions_count: 1 } });
    renderPage(cloudBackup("this-pc"), restored(null), { uploadRemoteBackup });
    fireEvent.click(screen.getByRole("button", { name: "Back up now" }));
    expect(await screen.findByText("Cloud backup uploaded with 1 game and 1 session.")).toBeTruthy();
  });

  it("reads again after early refusal", async () => {
    // Back up now comes too soon after an automatic backup, which then shows.
    const listBackups = vi.fn(async () => [cloudBackup("this-pc")]);
    const uploadRemoteBackup = vi.fn(async () => {
      throw { kind: "cloud", message: "wait at least 15 minutes between cloud backups" };
    });
    renderPage(cloudBackup("this-pc"), restored(null), { listBackups, uploadRemoteBackup });
    await waitFor(() => expect(listBackups).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Back up now" }));
    expect(await screen.findByText("Wait at least 15 minutes between cloud backups")).toBeTruthy();
    await waitFor(() => expect(listBackups).toHaveBeenCalledTimes(2));
  });

  it("shows how long cleanup failed", async () => {
    const getStorage = vi.fn(async () => ({
      backup_bytes: 0,
      artwork_bytes: 0,
      limit_bytes: 1,
      cleanup_failing_secs: 3 * 60 * 60,
    }));
    renderPage(cloudBackup("this-pc"), restored(null), { getStorage });
    expect(await screen.findByText(/hourly cleanup of this account has failed for 3h/)).toBeTruthy();
  });

  it("says when automatic backups run", () => {
    renderPage(cloudBackup("this-pc"), restored(null));
    expect(screen.getByText("Back up automatically")).toBeTruthy();
    expect(screen.getByText("After you play, at most every hour, and once a day.")).toBeTruthy();
  });

  it("shows why the merge failed", () => {
    renderPage(cloudBackup("this-pc"), restored(null), { autoMergeError: "Could not reach the cloud server." });
    expect(screen.getByText(/backups of your other PCs failed: Could not reach the cloud server/)).toBeTruthy();
  });

  it("says server ended sign-in", () => {
    renderPage(cloudBackup("this-pc"), restored(null), { account: null, signInEnded: true });
    expect(screen.getByText(/no longer signed in to the cloud server/)).toBeTruthy();
  });

  it("offers unlock for a locked sign-in", async () => {
    const unlock = vi.fn(async () => {});
    renderPage(cloudBackup("this-pc"), restored(null), { account: null, locked: true, unlock });
    expect(screen.getByText(/keeps its credential store locked/)).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Your server" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(unlock).toHaveBeenCalledOnce());
  });
});
