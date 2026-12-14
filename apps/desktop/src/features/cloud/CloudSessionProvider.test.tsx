// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsContext } from "@/features/settings/settings-context";
import { AFTER_PLAY_EVENT, CLOUD_SIGN_IN_READ_EVENT } from "@/lib/constants";
import {
  checkCloudServer,
  cloudAccount,
  cloudBackUpIfDue,
  cloudBackups,
  cloudDeleteAccount,
  cloudFinish,
  cloudFinishQuietly,
  cloudMergeDue,
  cloudOldAccount,
  cloudPending,
  cloudReclaimPc,
  cloudSignIn,
  cloudSignOut,
  cloudSignUp,
  isDevelopmentBuild,
  protectWindow,
  trustServerCertificate,
} from "@/lib/tauri";
import type { AutoMerge, CloudAccount, CloudServerInfo, PendingStep } from "@/lib/types";
import { usageReadsSettled } from "@/features/phone/usage-read";
import { useCloudSession, type CloudSessionContextValue } from "./cloud-context";
import { CloudSessionProvider } from "./CloudSessionProvider";
import { ServerForm } from "./ServerForm";
import { fakeSettings } from "@/test/settings";
import { settle, waitUntil } from "@/test/waits";

vi.mock("@tauri-apps/plugin-log", () => ({ info: vi.fn(async () => {}), warn: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@/features/phone/usage-read", () => ({ usageReadsSettled: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({
  checkCloudServer: vi.fn(),
  cloudAccount: vi.fn(),
  cloudBackUpIfDue: vi.fn(async () => null),
  cloudBackups: vi.fn(async () => []),
  cloudDeleteAccount: vi.fn(async () => {}),
  cloudFinish: vi.fn(),
  cloudFinishQuietly: vi.fn(async () => null),
  cloudMergeDue: vi.fn(async () => []),
  cloudMoveOldAccount: vi.fn(),
  cloudNewRecoveryKey: vi.fn(),
  cloudOldAccount: vi.fn(async () => null),
  cloudPending: vi.fn(async () => null),
  cloudReclaimPc: vi.fn(async () => {}),
  cloudSignIn: vi.fn(async () => {}),
  cloudSignOut: vi.fn(async () => {}),
  cloudSignUp: vi.fn(),
  isDevelopmentBuild: vi.fn(async () => false),
  protectWindow: vi.fn(async (protect: boolean) => protect),
  trustServerCertificate: vi.fn(async () => {}),
}));
const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  }),
}));

const ACCOUNT: CloudAccount = { server: "https://vaultime.example.com", username: "player", account_id: "account-1" };
const MOVED = { kind: "writer_moved", message: "another Vaultime now backs up as this PC." };
const LOCKED = { kind: "locked", message: "the credential store of this PC is locked." };

/** The provider, with `children` beside it, on a PC whose settings hold `values`. */
function start(values: Record<string, string> = {}, read = true, children: React.ReactNode = <span />) {
  const save = vi.fn(async () => {});
  render(
    <SettingsContext.Provider value={fakeSettings(values, { read, store: save })}>
      <CloudSessionProvider>{children}</CloudSessionProvider>
    </SettingsContext.Provider>,
  );
  return save;
}

/** What the pages see of the cloud, kept up to date. */
function watch() {
  const seen: { current: CloudSessionContextValue | null } = { current: null };
  function Watch() {
    seen.current = useCloudSession();
    return null;
  }
  return { seen, element: <Watch /> };
}

beforeEach(() => {
  vi.mocked(cloudAccount).mockReset().mockResolvedValue(ACCOUNT);
  vi.mocked(cloudOldAccount).mockReset().mockResolvedValue(null);
  vi.mocked(cloudPending).mockReset().mockResolvedValue(null);
  vi.mocked(cloudFinishQuietly).mockReset().mockResolvedValue(null);
  vi.mocked(cloudBackUpIfDue).mockReset().mockResolvedValue(null);
  vi.mocked(cloudMergeDue).mockReset().mockResolvedValue([]);
});

describe("the automatic cloud backup", () => {
  it("checks once signed in", async () => {
    // The core merges what is due and backs up when one is due.
    start({ cloud_backup: "true" });
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalled());
    expect(cloudBackUpIfDue).toHaveBeenCalled();
  });

  it("only merges while off", async () => {
    // The automatic backup is off, so no upload is asked for.
    start({ cloud_backup: "true", cloud_auto_backup_enabled: "false" });
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalled());
    expect(cloudBackUpIfDue).not.toHaveBeenCalled();
  });

  it("asks nothing while signed out", async () => {
    vi.mocked(cloudAccount).mockResolvedValue(null);
    start({ cloud_backup: "true" });
    await waitUntil(() => expect(cloudAccount).toHaveBeenCalled());
    await settle();
    expect(cloudMergeDue).not.toHaveBeenCalled();
  });

  it("upload forgets other install", async () => {
    // A check before found another install backing up as this PC.
    vi.mocked(cloudBackUpIfDue).mockRejectedValueOnce(MOVED);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.writerMoved).not.toBeNull());
    vi.mocked(cloudBackUpIfDue).mockResolvedValueOnce({} as never);
    // Turning the automatic backup on checks at once.
    await act(async () => {
      await seen.current!.setAutoBackup(false);
      await seen.current!.setAutoBackup(true);
    });
    await waitUntil(() => expect(seen.current?.writerMoved).toBeNull());
  });

  it("waits until PC taken back", async () => {
    // Another install backs up as this PC, until the player takes its place back.
    vi.mocked(cloudBackUpIfDue).mockRejectedValue(MOVED);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.writerMoved).toBe("Another Vaultime now backs up as this PC."));
    expect(seen.current?.autoBackupError).toBe("Another Vaultime now backs up as this PC.");

    await act(async () => seen.current!.reclaimPc());
    expect(cloudReclaimPc).toHaveBeenCalledOnce();
    expect(seen.current?.writerMoved).toBeNull();
  });

  it("clears a merge failure after success", async () => {
    vi.mocked(cloudMergeDue).mockRejectedValueOnce({ kind: "offline", message: "could not reach the cloud server." });
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.autoMergeError).toBe("Could not reach the cloud server."));
    await act(async () => {
      await seen.current!.setAutoBackup(false);
      await seen.current!.setAutoBackup(true);
    });
    await waitUntil(() => expect(seen.current?.autoMergeError).toBeNull());
  });

  it("one check at a time", async () => {
    // A check asked for meanwhile joins the one that runs.
    let finish = () => {};
    vi.mocked(cloudMergeDue).mockImplementationOnce(() => new Promise((resolve) => (finish = () => resolve([]))));
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalledOnce());
    // Turning the automatic backup off and on checks at once each time.
    await act(async () => {
      await seen.current!.setAutoBackup(false);
      await seen.current!.setAutoBackup(true);
    });
    await settle();
    // It merges first, so the upload waits and carries what came in.
    expect(cloudMergeDue).toHaveBeenCalledOnce();
    expect(cloudBackUpIfDue).not.toHaveBeenCalled();

    // Both checks that joined bring one more after it.
    await act(async () => finish());
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledTimes(2));
    await settle();
    expect(cloudMergeDue).toHaveBeenCalledTimes(2);
    await act(async () => seen.current!.setAutoBackup(false));
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalledTimes(3));
    expect(cloudBackUpIfDue).toHaveBeenCalledTimes(2);
  });

  it("checks after play settled", async () => {
    start({ cloud_backup: "true" });
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledOnce());
    await settle();
    await act(async () => events.get(AFTER_PLAY_EVENT)?.());
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledTimes(2));
    expect(cloudMergeDue).toHaveBeenCalledTimes(2);
  });

  it("checks again after a join", async () => {
    let answer: (uploaded: null) => void = () => {};
    vi.mocked(cloudBackUpIfDue).mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
    start({ cloud_backup: "true" });
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledOnce());
    // Play settled while the check that started first still runs.
    await act(async () => events.get(AFTER_PLAY_EVENT)?.());
    await act(async () => answer(null));
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledTimes(2));
    await settle();
    expect(cloudMergeDue).toHaveBeenCalledTimes(2);
    expect(cloudBackUpIfDue).toHaveBeenCalledTimes(2);
  });

  it("usage read goes first", async () => {
    // A phone reads its usage history before the upload, so the upload carries it.
    let read = () => {};
    vi.mocked(usageReadsSettled).mockReturnValueOnce(new Promise((resolve) => (read = resolve)));
    start({ cloud_backup: "true" });
    await settle();
    expect(cloudMergeDue).not.toHaveBeenCalled();
    await act(async () => read());
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledOnce());
  });

  it("merges again after restore", async () => {
    // The other devices may hold newer play than the restored history.
    const tree = (reloads: number) => (
      <SettingsContext.Provider value={fakeSettings({ cloud_backup: "true" }, { reloads })}>
        <CloudSessionProvider>
          <span />
        </CloudSessionProvider>
      </SettingsContext.Provider>
    );
    const { rerender } = render(tree(0));
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalledOnce());
    await settle();
    rerender(tree(1));
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalledTimes(2));
  });

  it("checks again for new sign-in", async () => {
    // The account signed out and in while a check still ran.
    let finish = () => {};
    const waits: AutoMerge = {
      device_id: "laptop",
      name: "Laptop",
      backup_id: "backup-1",
      outcome: "new_key",
      sessions_added: 0,
      sessions_grown: 0,
    };
    vi.mocked(cloudMergeDue)
      .mockImplementationOnce(() => new Promise((resolve) => (finish = () => resolve([waits]))))
      .mockResolvedValueOnce([waits]);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalledOnce());
    await act(async () => seen.current!.signOut());
    await act(async () => seen.current!.signIn(ACCOUNT.server, "player", "four words in a row"));
    await settle();

    await act(async () => finish());
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalledTimes(2));
    await waitUntil(() => expect(seen.current?.waitingMerges).toEqual([waits]));
  });

  it("ended sign-in shows signed out", async () => {
    // The server ended the sign-in while the backups were listed.
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.account).toEqual(ACCOUNT));
    vi.mocked(cloudBackups).mockRejectedValueOnce({ kind: "signed_out", message: "sign in again." });
    vi.mocked(cloudAccount).mockResolvedValue(null);
    await act(async () => {
      await seen.current!.listBackups().catch(() => {});
    });
    await waitUntil(() => expect(seen.current?.account).toBeNull());
    // The Cloud page says why, until this PC signs in again.
    expect(seen.current?.signInEnded).toBe(true);
    vi.mocked(cloudAccount).mockResolvedValue(ACCOUNT);
    await act(async () => seen.current!.signIn(ACCOUNT.server, "player", "four words in a row"));
    expect(seen.current?.signInEnded).toBe(false);
  });
});

describe("a credential store locked to reads that never ask", () => {
  it("waits for the front read", async () => {
    vi.mocked(cloudAccount).mockRejectedValue(LOCKED);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.locked).toBe(true));
    expect(seen.current?.account).toBeNull();
    expect(cloudAccount).toHaveBeenCalledWith();
    await settle();
    expect(cloudMergeDue).not.toHaveBeenCalled();
    // The window came in front and the player unlocked the store.
    vi.mocked(cloudAccount).mockResolvedValue(ACCOUNT);
    await act(async () => events.get(CLOUD_SIGN_IN_READ_EVENT)?.());
    await waitUntil(() => expect(seen.current?.account).toEqual(ACCOUNT));
    expect(seen.current?.locked).toBe(false);
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalled());
  });

  it("reads again after a front read", async () => {
    let fail: (error: unknown) => void = () => {};
    vi.mocked(cloudAccount)
      .mockReturnValueOnce(new Promise((_, reject) => (fail = reject)))
      .mockResolvedValue(ACCOUNT);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(cloudAccount).toHaveBeenCalledOnce());
    await act(async () => events.get(CLOUD_SIGN_IN_READ_EVENT)?.());
    await act(async () => fail(LOCKED));
    await waitUntil(() => expect(seen.current?.account).toEqual(ACCOUNT));
    expect(seen.current?.locked).toBe(false);
  });

  it("unlocks, then decides backup", async () => {
    vi.mocked(cloudAccount).mockRejectedValue(LOCKED);
    const { seen, element } = watch();
    const save = start({}, true, element);
    await waitUntil(() => expect(seen.current?.locked).toBe(true));
    expect(save).not.toHaveBeenCalled();
    vi.mocked(cloudAccount).mockResolvedValue(ACCOUNT);
    await act(async () => seen.current!.unlock());
    expect(cloudAccount).toHaveBeenCalledWith(true);
    expect(seen.current?.account).toEqual(ACCOUNT);
    expect(save).toHaveBeenCalledWith("cloud_backup", "true");
  });

  it("locked check waits for unlock", async () => {
    vi.mocked(cloudBackUpIfDue).mockRejectedValue(LOCKED);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.locked).toBe(true));
    expect(seen.current?.account).toEqual(ACCOUNT);
    expect(seen.current?.autoBackupError).toBeNull();
    vi.mocked(cloudBackUpIfDue).mockResolvedValue(null);
    await act(async () => seen.current!.unlock());
    expect(seen.current?.locked).toBe(false);
    await waitUntil(() => expect(cloudBackUpIfDue).toHaveBeenCalledTimes(2));
  });
});

describe("signing in and out", () => {
  it("sign-in reads kept account", async () => {
    // Signing out forgets the note of another install left from the sign-in before.
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudBackUpIfDue).mockRejectedValueOnce(MOVED);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.initializing).toBe(false));
    expect(seen.current?.account).toBeNull();

    await act(async () => seen.current!.signIn(ACCOUNT.server, "player", "four words in a row"));
    expect(cloudSignIn).toHaveBeenCalledWith(ACCOUNT.server, "player", "four words in a row");
    expect(seen.current?.account).toEqual(ACCOUNT);

    await act(async () => seen.current!.signOut());
    expect(cloudSignOut).toHaveBeenCalledOnce();
    expect(seen.current?.account).toBeNull();
    expect(seen.current?.writerMoved).toBeNull();
  });

  it("forgets a deleted account", async () => {
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.account).toEqual(ACCOUNT));
    await act(async () => {
      await seen.current!.deleteAccount("my password");
    });
    expect(cloudDeleteAccount).toHaveBeenCalledWith("my password");
    expect(seen.current?.account).toBeNull();
  });
});

/** What the core hands back for a sign-up. */
function shownKey() {
  return { key: "7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G" };
}

describe("a step whose answer got lost", () => {
  const SIGN_UP: PendingStep = { step: "sign_up", server: ACCOUNT.server, username: "player" };

  it("shows after the failed step", async () => {
    vi.mocked(cloudAccount).mockResolvedValue(null);
    vi.mocked(cloudSignUp).mockRejectedValueOnce({ kind: "offline", message: "the server's answer got lost." });
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.initializing).toBe(false));
    vi.mocked(cloudPending).mockResolvedValue(SIGN_UP);
    await act(async () => {
      await seen.current!.signUp(ACCOUNT.server, "player", "four words in a row", null).catch(() => {});
    });
    expect(seen.current?.pending).toEqual(SIGN_UP);
    expect(seen.current?.recoveryKey).toBeNull();
  });

  it("finishes with its key", async () => {
    // As after a restart, read from the core.
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudPending).mockResolvedValueOnce(SIGN_UP);
    vi.mocked(cloudFinish).mockResolvedValueOnce(shownKey());
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.pending).toEqual(SIGN_UP));
    await act(async () => seen.current!.finish());
    expect(seen.current?.recoveryKey).toEqual({ key: shownKey().key, replaced: false, exposed: null });
    expect(seen.current?.account).toEqual(ACCOUNT);
    expect(seen.current?.pending).toBeNull();
  });

  it("signs out after a deletion", async () => {
    vi.mocked(cloudPending).mockResolvedValueOnce({ ...SIGN_UP, step: "delete_account" });
    vi.mocked(cloudFinish).mockResolvedValueOnce(null);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.pending?.step).toBe("delete_account"));
    await act(async () => seen.current!.finish());
    expect(seen.current?.account).toBeNull();
    expect(seen.current?.pending).toBeNull();
    expect(seen.current?.recoveryKey).toBeNull();
  });

  it("finishes a sign-in by itself", async () => {
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudPending).mockResolvedValueOnce({ ...SIGN_UP, step: "sign_in" });
    vi.mocked(cloudFinishQuietly).mockResolvedValueOnce("sign_in");
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.account).toEqual(ACCOUNT));
    expect(seen.current?.pending).toBeNull();
    expect(cloudFinish).not.toHaveBeenCalled();
  });

  it("checks after a change finished", async () => {
    // A new password whose answer got lost, finished before the merges.
    vi.mocked(cloudPending).mockResolvedValueOnce({ ...SIGN_UP, step: "new_password" });
    vi.mocked(cloudFinishQuietly).mockResolvedValueOnce("new_password");
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalled());
    expect(vi.mocked(cloudFinishQuietly).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(cloudMergeDue).mock.invocationCallOrder[0],
    );
    await waitUntil(() => expect(seen.current?.pending).toBeNull());
  });

  it("signs out after a quiet deletion", async () => {
    vi.mocked(cloudPending).mockResolvedValueOnce({ ...SIGN_UP, step: "delete_account" });
    vi.mocked(cloudFinishQuietly).mockResolvedValueOnce("delete_account");
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(cloudFinishQuietly).toHaveBeenCalled());
    await waitUntil(() => expect(seen.current?.account).toBeNull());
    expect(seen.current?.pending).toBeNull();
  });
});

describe("the recovery key", () => {
  it("stays until player saved it", async () => {
    // The recovery key shows over any page after a sign-up.
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudSignUp).mockResolvedValueOnce(shownKey());
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.initializing).toBe(false));
    await act(async () => seen.current!.signUp(ACCOUNT.server, "player", "four words in a row", null));
    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain("7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G");
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitUntil(() => expect(seen.current?.recoveryKey).toBeNull());
  });

  it("protects window while key shows", async () => {
    // The protection starts before the dialog's first frame and ends when it closes.
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudSignUp).mockResolvedValueOnce(shownKey());
    let protect = () => {};
    vi.mocked(protectWindow)
      .mockClear()
      .mockImplementationOnce(() => new Promise((resolve) => (protect = () => resolve(true))));
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.initializing).toBe(false));
    let signedUp = Promise.resolve();
    act(() => {
      signedUp = seen.current!.signUp(ACCOUNT.server, "player", "four words in a row", null);
    });
    await waitUntil(() => expect(protectWindow).toHaveBeenCalledWith(true));
    expect(screen.queryByRole("dialog")).toBeNull();

    await act(async () => {
      protect();
      await signedUp;
    });
    expect((await screen.findByRole("dialog")).textContent).toContain("7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G");
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(vi.mocked(protectWindow).mock.calls).toEqual([[true], [false]]);
  });

  it("hides the key when unprotected", async () => {
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudSignUp).mockResolvedValueOnce(shownKey());
    vi.mocked(protectWindow).mockRejectedValueOnce(new Error("no window"));
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.initializing).toBe(false));
    await act(() => seen.current!.signUp(ACCOUNT.server, "player", "four words in a row", null));
    const shown = await screen.findByRole("dialog");
    expect(shown.textContent).not.toContain("7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G");
    expect(shown.textContent).toContain("so the key stays hidden. No window.");
    fireEvent.click(screen.getByRole("button", { name: "Show anyway" }));
    expect(screen.getByRole("dialog").textContent).toContain("7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G");
  });

  it("shows despite failed sign-in read", async () => {
    // The account exists, so the player needs its key.
    vi.mocked(cloudAccount).mockResolvedValueOnce(null);
    vi.mocked(cloudSignUp).mockResolvedValueOnce(shownKey());
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(seen.current?.initializing).toBe(false));
    vi.mocked(cloudAccount).mockRejectedValueOnce({ kind: "cloud", message: "the credential store is locked" });
    await act(async () => {
      await seen.current!.signUp(ACCOUNT.server, "player", "four words in a row", null).catch(() => {});
    });
    expect(seen.current?.recoveryKey?.key).toBe("7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G");
  });
});

describe("answers about an account no longer shown", () => {
  it("are dropped after signing out", async () => {
    let answer: (merges: never[]) => void = () => {};
    vi.mocked(cloudMergeDue).mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
    vi.mocked(cloudBackUpIfDue).mockRejectedValueOnce(MOVED);
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await waitUntil(() => expect(cloudMergeDue).toHaveBeenCalled());
    await act(async () => seen.current!.signOut());
    expect(seen.current?.writerMoved).toBeNull();
    await act(async () => answer([]));
    expect(seen.current?.writerMoved).toBeNull();
    expect(seen.current?.autoBackupError).toBeNull();
  });

  it("never replace newer sign-in", async () => {
    // The sign-in finished while the kept one was still being read.
    let kept: (account: CloudAccount | null) => void = () => {};
    vi.mocked(cloudAccount).mockReturnValueOnce(new Promise((resolve) => (kept = resolve)));
    const { seen, element } = watch();
    start({ cloud_backup: "true" }, true, element);
    await act(async () => seen.current!.signIn(ACCOUNT.server, "player", "four words in a row"));
    expect(seen.current?.account).toEqual(ACCOUNT);
    await act(async () => kept(null));
    expect(seen.current?.account).toEqual(ACCOUNT);
  });
});

describe("the server of the Cloud page", () => {
  const first: CloudServerInfo = { address: "https://first.example.com", signups_open: true, signup_code_required: false };
  const second: CloudServerInfo = { address: "https://second.example.com", signups_open: true, signup_code_required: false };

  /** A signed out PC that connected to `first` before. */
  function startSignedOut(children: React.ReactNode = null) {
    vi.mocked(cloudAccount).mockResolvedValue(null);
    return start({ cloud_backup: "true", cloud_server: first.address }, true, (
      <>
        <ServerForm />
        {children}
      </>
    ));
  }

  /** The button once it takes a click, as the form stays busy a moment after a check showed it. */
  async function ready(name: string) {
    const button = await screen.findByRole("button", { name });
    await waitUntil(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    return button;
  }

  function connectTo(address: string) {
    fireEvent.change(screen.getByLabelText("Server address"), { target: { value: address } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
  }

  beforeEach(() => {
    vi.mocked(checkCloudServer).mockReset();
  });

  it("brings back last server once", async () => {
    // Change then stays on the address field instead of checking again.
    vi.mocked(checkCloudServer).mockResolvedValue(first);
    startSignedOut();
    fireEvent.click(await screen.findByRole("button", { name: "Change" }));
    await settle();
    expect(screen.getByLabelText("Server address")).toBeTruthy();
    expect(checkCloudServer).toHaveBeenCalledTimes(1);
  });

  it("trusts own certificate by fingerprint", async () => {
    // The player sees the fingerprint and connects once they trust it.
    const fingerprint = Array.from({ length: 32 }, () => "AB").join(":");
    vi.mocked(checkCloudServer)
      .mockRejectedValueOnce(new Error("no answer"))
      .mockRejectedValueOnce({ kind: "untrusted_certificate", message: "This server answers with a certificate of its own.", fingerprint })
      .mockResolvedValueOnce(second);
    startSignedOut();
    connectTo("192.168.1.20:8080");
    fireEvent.click(await ready("Trust this certificate"));
    expect(screen.getByText(fingerprint)).toBeTruthy();
    expect(await screen.findByText("second.example.com")).toBeTruthy();
    expect(trustServerCertificate).toHaveBeenCalledWith("192.168.1.20:8080", fingerprint);
    expect(checkCloudServer).toHaveBeenLastCalledWith("192.168.1.20:8080");
  });

  it("says when certificate changed", async () => {
    // The server answers with another certificate than the one trusted.
    const fingerprint = Array.from({ length: 32 }, () => "EF").join(":");
    const refused = { kind: "untrusted_certificate", message: "This server answers with another certificate.", fingerprint };
    vi.mocked(checkCloudServer)
      .mockRejectedValueOnce(new Error("no answer"))
      .mockRejectedValueOnce({ ...refused, changed: false })
      .mockRejectedValueOnce({ ...refused, changed: true });
    startSignedOut();
    connectTo("192.168.1.20:8080");
    expect(await screen.findByText(fingerprint)).toBeTruthy();
    expect(screen.queryByText(/changed since you trusted it/)).toBeNull();

    fireEvent.click(await ready("Connect"));
    expect(await screen.findByText(/changed since you trusted it/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Trust this certificate" })).toBeTruthy();
  });

  it("certificate stays with its address", async () => {
    // Typing another address hides the fingerprint and Trust.
    const fingerprint = Array.from({ length: 32 }, () => "CD").join(":");
    vi.mocked(checkCloudServer)
      .mockRejectedValueOnce(new Error("no answer"))
      .mockRejectedValueOnce({ kind: "untrusted_certificate", message: "This server answers with a certificate of its own.", fingerprint });
    startSignedOut();
    connectTo(" 192.168.1.20:8080 ");
    expect(await screen.findByText(fingerprint)).toBeTruthy();
    expect(checkCloudServer).toHaveBeenLastCalledWith("192.168.1.20:8080");

    fireEvent.change(screen.getByLabelText("Server address"), { target: { value: "192.168.1.21:8080" } });
    expect(screen.queryByText(fingerprint)).toBeNull();
    expect(screen.queryByRole("button", { name: "Trust this certificate" })).toBeNull();
  });

  it("keeps newer server over older", async () => {
    // The check of the last server answers after the player connected to another.
    let answerFirst: (info: CloudServerInfo) => void = () => {};
    vi.mocked(checkCloudServer).mockImplementation((address) =>
      address === first.address ? new Promise((resolve) => (answerFirst = resolve)) : Promise.resolve(second),
    );
    const save = startSignedOut();
    await waitUntil(() => expect(checkCloudServer).toHaveBeenCalledWith(first.address));
    connectTo("second.example.com");
    expect(await screen.findByText("second.example.com")).toBeTruthy();
    answerFirst(first);
    await settle();
    expect(screen.queryByText("first.example.com")).toBeNull();
    expect(save).not.toHaveBeenCalledWith("cloud_server", first.address);
  });

  it("rechecks server after refused sign-up", async () => {
    // The server asks for a sign-up code since, which then shows.
    vi.mocked(checkCloudServer)
      .mockResolvedValueOnce(first)
      .mockResolvedValueOnce({ ...first, signup_code_required: true });
    vi.mocked(cloudSignUp).mockRejectedValue({ kind: "cloud", message: "this server needs a sign-up code" });
    function SignUp() {
      const { signUp } = useCloudSession();
      const [error, setError] = useState("");
      return (
        <>
          <button onClick={() => signUp(first.address, "friend", "four words in a row", null).catch(setError)}>
            Sign up
          </button>
          {error && <p>Refused</p>}
        </>
      );
    }
    startSignedOut(<SignUp />);
    expect(await screen.findByText("It takes new accounts.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sign up" }));
    expect(await screen.findByText("Refused")).toBeTruthy();
    expect(await screen.findByText("It takes new accounts with a sign-up code.")).toBeTruthy();
    expect(checkCloudServer).toHaveBeenCalledTimes(2);
  });
});

describe("deciding cloud backup on a PC from before the switch", () => {
  it("keeps on while signed in", async () => {
    const save = start();
    await waitUntil(() => expect(save).toHaveBeenCalledWith("cloud_backup", "true"));
  });

  it("keeps on for 0.7 sign-in", async () => {
    // The account of 0.7 can still move.
    vi.mocked(cloudAccount).mockResolvedValue(null);
    vi.mocked(cloudOldAccount).mockResolvedValue({ server: ACCOUNT.server, username: "player@example.com", has_backup_key: true });
    const save = start();
    await waitUntil(() => expect(save).toHaveBeenCalledWith("cloud_backup", "true"));
  });

  it("off without stored sign-in", async () => {
    vi.mocked(cloudAccount).mockResolvedValue(null);
    const save = start();
    await waitUntil(() => expect(save).toHaveBeenCalledWith("cloud_backup", "false"));
  });

  it("decides nothing on unreadable store", async () => {
    vi.mocked(cloudAccount).mockRejectedValue({ kind: "cloud", message: "the credential store is locked" });
    const save = start();
    await waitUntil(() => expect(cloudAccount).toHaveBeenCalled());
    await settle();
    expect(save).not.toHaveBeenCalled();
  });

  it("decides nothing on unreadable settings", async () => {
    vi.mocked(cloudAccount).mockResolvedValue(null);
    const save = start({}, false);
    await waitUntil(() => expect(cloudAccount).toHaveBeenCalled());
    await settle();
    expect(save).not.toHaveBeenCalled();
  });

  it("decides nothing in development build", async () => {
    // A development build keeps a sign-in of its own.
    vi.mocked(isDevelopmentBuild).mockResolvedValueOnce(true);
    vi.mocked(cloudAccount).mockResolvedValue(null);
    const save = start();
    await waitUntil(() => expect(cloudAccount).toHaveBeenCalled());
    await settle();
    expect(save).not.toHaveBeenCalled();
  });

  it("reads no sign-in while off", async () => {
    const save = start({ cloud_backup: "false" });
    await settle();
    expect(cloudAccount).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
  });
});

describe("its value", () => {
  it("stays same until something changes", async () => {
    // Its calls stay the same after a change too.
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
    expect(changed.signIn).toBe(first.signIn);
    expect(changed.listBackups).toBe(first.listBackups);
  });
});
