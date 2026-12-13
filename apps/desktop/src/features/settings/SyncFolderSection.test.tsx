// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type ContextType, StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { SettingsContext } from "@/features/settings/settings-context";
import { SyncFolderContext } from "@/features/settings/sync-folder-context";
import { SYNC_FOLDER_STEP_POLL_MS, SYNC_FOLDER_WAIT_MS, SYNC_JOIN_POLL_MS } from "@/lib/constants";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { AutoMerge, FolderKeyState, FolderPc, FolderStep, JoinOffer, LocalBackupSummary } from "@/lib/types";
import { SyncFolderSection } from "./SyncFolderSection";
import { fakeSettings } from "@/test/settings";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => "D:\\Dropbox"), save: vi.fn() }));
vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({
  getSyncFolder: vi.fn(),
  setSyncFolder: vi.fn(),
  syncFolderKeyState: vi.fn(async () => null),
  syncFolderStepRuns: vi.fn(async () => null),
  unlockSyncFolderKey: vi.fn(async () => {}),
  openSyncFolderWithRecoveryKey: vi.fn(),
  changeSyncFolderKey: vi.fn(),
  confirmSyncFolderRecoveryKey: vi.fn(async () => {}),
  letGoOfSyncFolderPick: vi.fn(async () => {}),
  openSyncFolderWithAccount: vi.fn(async () => false),
  cloudAccount: vi.fn(async () => null),
  cloudDevices: vi.fn(async () => []),
  encryptSyncFolder: vi.fn(),
  deleteSyncFolderPlainBackups: vi.fn(async () => {}),
  offerSyncFolderCode: vi.fn(),
  lookAtSyncFolderCode: vi.fn(),
  letInSyncFolderPc: vi.fn(),
  endSyncFolderCode: vi.fn(async () => {}),
  takeSyncFolderCode: vi.fn(),
  waitForSyncFolderKey: vi.fn(),
  stopWaitingForSyncFolderKey: vi.fn(async () => {}),
  syncFolderSaveRecoveryKey: vi.fn(),
  cloudSaveRecoveryKey: vi.fn(),
  protectWindow: vi.fn(async () => true),
  listSyncFolderPcs: vi.fn(),
  previewSyncMerge: vi.fn(),
  inspectSyncBackup: vi.fn(),
  restoreSyncBackup: vi.fn(),
  discardSyncMerge: vi.fn(async () => {}),
  listBackupSnapshots: vi.fn(async () => []),
}));

const FOLDER = "D:\\Dropbox\\Vaultime";
const RECOVERY_KEY = "7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G";
const SHOWN = { key: RECOVERY_KEY, check: "ab".repeat(16) };

function keyState(changes: Partial<FolderKeyState> = {}): FolderKeyState {
  return {
    encryption: "open",
    key_file_gone: false,
    key_damaged: false,
    kept_key: "never",
    changed_by: null,
    changed_here: false,
    unchecked: [],
    forged: [],
    key_file_missing: false,
    unread: 0,
    recovery_key: "kept",
    account_refused: null,
    ...changes,
  };
}

const OPEN = keyState();

/**
 * Has the core tell a folder this PC lacks the key of until `opened`, as
 * the section reads the key again after each try with the account.
 */
function lockedUntil(opened: () => boolean) {
  vi.mocked(api.syncFolderKeyState).mockImplementation(async () =>
    opened() ? OPEN : keyState({ encryption: "locked" }),
  );
}

function pc(deviceId: string, name: string, changes: Partial<FolderPc> = {}): FolderPc {
  return {
    device_id: deviceId,
    name,
    backup_id: `${deviceId}-backup`,
    backup_created_at: "2026-11-16T20:00:00.000Z",
    sessions_count: 12,
    this_pc: false,
    merged_before: false,
    newer: true,
    storage: "sealed",
    ...changes,
  };
}

function laptopBackup(): LocalBackupSummary {
  return {
    backup_id: "laptop-backup",
    backup_version: 1,
    created_at: "2026-11-16T20:00:00.000Z",
    app_version: "0.6.0",
    source_device_id: "laptop",
    overall_checksum: "checksum",
    games_count: 7,
    sessions_count: 52,
    assets_count: 7,
    asset_file_count: 7,
    backup_path: "C:\\staging\\laptop\\backup",
    continues_as: { device_id: "laptop", name: "Laptop" },
  };
}

/** The section on a PC with the library and settings around it. */
function renderSection(values: Record<string, string> = {}, waiting: AutoMerge[] = [], strict = false) {
  const library = {
    sessions: [],
    games: [],
    refresh: vi.fn(async () => {}),
    thisDeviceId: "desktop",
  } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  const settings = fakeSettings(values);
  const tree = (merges: AutoMerge[]) => (
    <SettingsContext.Provider value={settings}>
      <LibraryContext.Provider value={library}>
        <SyncFolderContext.Provider value={{ waiting: merges }}>
          <SyncFolderSection />
        </SyncFolderContext.Provider>
      </LibraryContext.Provider>
    </SettingsContext.Provider>
  );
  const drawn = (merges: AutoMerge[]) => (strict ? <StrictMode>{tree(merges)}</StrictMode> : tree(merges));
  const { unmount, rerender } = render(drawn(waiting));
  // The merges that wait after the next automatic check.
  const wait = (merges: AutoMerge[]) => rerender(drawn(merges));
  return { unmount, wait };
}

/** The section, where it says what failed. */
const section = () => screen.getByRole("heading", { level: 2, name: "Sync folder" }).closest("section")!;

/**
 * A core that runs one step at a time for the quiet tries with the account:
 * one while another runs is refused, and each holds the lock until `letGo`
 * and then ends with the keyring locked.
 */
function oneTryAtATime() {
  let running = false;
  let phase: FolderStep = "account";
  let release: () => void = () => {};
  vi.mocked(api.syncFolderStepRuns).mockImplementation(async () => (running ? phase : null));
  vi.mocked(api.openSyncFolderWithAccount)
    .mockClear()
    .mockImplementation(async () => {
      if (running) throw "Another sync folder step is still running. Try again once it is done.";
      running = true;
      await new Promise<void>((resolve) => {
        release = resolve;
      });
      running = false;
      throw { kind: "locked", message: "The credential store is locked." };
    });
  return {
    letGo: () => act(async () => release()),
    /** The try got its copy and waits for the folder. */
    atFolder: () => {
      phase = "folder";
    },
  };
}

/** Moves the clock past the dialog's next looks until `find` finds what they bring. */
async function afterLooks(find: () => HTMLElement): Promise<HTMLElement> {
  for (let looks = 0; looks < 10; looks++) {
    await act(async () => vi.advanceTimersByTime(SYNC_JOIN_POLL_MS));
    try {
      return find();
    } catch {
      // Not yet.
    }
  }
  return find();
}

/**
 * Moves the clock past the section's looks at the core until `check`
 * passes, as they start once its effects ran, which may come after what it
 * shows.
 */
async function afterPolls(check: () => void) {
  for (let polls = 0; polls < 10; polls++) {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SYNC_FOLDER_STEP_POLL_MS);
    });
    try {
      check();
      return;
    } catch {
      // Not yet.
    }
  }
  check();
}

describe("the sync folder in Settings", () => {
  beforeEach(() => {
    vi.mocked(api.getSyncFolder).mockReset();
    vi.mocked(api.setSyncFolder).mockReset();
    vi.mocked(api.listSyncFolderPcs).mockReset();
    vi.mocked(api.discardSyncMerge).mockClear();
    vi.mocked(api.syncFolderKeyState).mockReset();
    vi.mocked(api.syncFolderStepRuns).mockReset();
    vi.mocked(api.openSyncFolderWithAccount).mockReset();
    vi.mocked(api.unlockSyncFolderKey).mockClear();
  });

  it("copies backup into chosen folder", async () => {
    // The PCs whose backups are in the folder show after the copy.
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs)
      .mockResolvedValueOnce([])
      .mockResolvedValue([pc("desktop", "Desktop", { this_pc: true }), pc("laptop", "Laptop")]);
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: FOLDER, recovery_key: null, no_keyring: false });
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    expect(await screen.findByText(FOLDER)).toBeTruthy();
    expect(api.setSyncFolder).toHaveBeenCalledWith("D:\\Dropbox");
    expect(screen.getByText("Desktop, this PC")).toBeTruthy();
    expect(screen.getByText(/Keeps the newest three daily backups and the newest two after play\./)).toBeTruthy();
    expect(screen.getByText(/After the first merge, newer backups come in by themselves/)).toBeTruthy();
    expect(screen.getByText(/Choose the same folder on your other PCs/)).toBeTruthy();
  });

  it("shows earlier step as running", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(null);
    // The section is shown again while a step started before still runs.
    vi.mocked(api.syncFolderStepRuns)
      .mockResolvedValueOnce("folder")
      .mockResolvedValueOnce("folder")
      .mockResolvedValue(null);
    renderSection();

    expect(await screen.findByText("A step on the sync folder is still running.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Stop" }) as HTMLButtonElement).disabled).toBe(true);
    await afterPolls(() => expect(screen.queryByText(/sync folder is still running/)).toBeNull());
    expect(api.syncFolderStepRuns).toHaveBeenCalledTimes(3);
    expect((screen.getByRole("button", { name: "Stop" }) as HTMLButtonElement).disabled).toBe(false);
    vi.useRealTimers();
  });

  it("encrypts a new folder", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValueOnce([]).mockResolvedValue([pc("desktop", "Desktop", { this_pc: true })]);
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: FOLDER, recovery_key: SHOWN, no_keyring: false });
    vi.mocked(api.syncFolderKeyState)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(keyState({ recovery_key: "unconfirmed" }))
      .mockResolvedValue(OPEN);
    vi.mocked(api.confirmSyncFolderRecoveryKey).mockClear();
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    expect(await screen.findByText(RECOVERY_KEY)).toBeTruthy();
    // Not kept until the player says so, which the dialog asks.
    expect(await screen.findByText("Desktop, this PC")).toBeTruthy();
    expect(screen.queryByText(/new recovery key/)).toBeNull();
    expect(api.protectWindow).toHaveBeenCalledWith(true);
    expect(screen.getByText("Recovery key of the sync folder")).toBeTruthy();
    const done = screen.getByRole("button", { name: "Done" });
    expect(done).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(api.confirmSyncFolderRecoveryKey).not.toHaveBeenCalled();
    fireEvent.click(done);
    await waitFor(() => expect(screen.queryByText(RECOVERY_KEY)).toBeNull());
    expect(api.confirmSyncFolderRecoveryKey).toHaveBeenCalledOnce();
    expect(api.confirmSyncFolderRecoveryKey).toHaveBeenCalledWith(SHOWN.check);
    expect(api.protectWindow).toHaveBeenLastCalledWith(false);
    expect(screen.getByText(/encrypted with a key your PCs share/)).toBeTruthy();
    expect(screen.getByText("Encrypted. Your PCs share the key.")).toBeTruthy();
  });

  it("hides key from shared screen", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: FOLDER, recovery_key: SHOWN, no_keyring: false });
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(null).mockResolvedValue({ ...OPEN, recovery_key: "unconfirmed" });
    // The system cannot keep the window out of screenshots.
    vi.mocked(api.protectWindow).mockResolvedValueOnce(false);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    expect(await screen.findByText(/cannot keep the window out of screenshots, recordings and shared screens, so the key stays hidden/)).toBeTruthy();
    expect(screen.queryByText(RECOVERY_KEY)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show anyway" }));
    expect(screen.getByText(RECOVERY_KEY)).toBeTruthy();
  });

  it("leaves no hold once closed", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(null).mockResolvedValue({ ...OPEN, recovery_key: "unconfirmed" });
    const chosen = { folder: FOLDER, recovery_key: SHOWN, no_keyring: false };
    const held = () =>
      vi.mocked(api.protectWindow).mock.calls.reduce((holds, [protect]) => holds + (protect ? 1 : -1), 0);

    // Closed while the pick runs, which ends after.
    let pick: (answer: typeof chosen) => void = () => {};
    vi.mocked(api.setSyncFolder).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          pick = resolve;
        }),
    );
    vi.mocked(api.protectWindow).mockClear();
    const first = renderSection();
    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    await waitFor(() => expect(api.setSyncFolder).toHaveBeenCalled());
    first.unmount();
    pick(chosen);
    await waitFor(() => expect(api.protectWindow).toHaveBeenCalledWith(false));
    expect(held()).toBe(0);

    // Closed while the key shows.
    vi.mocked(api.setSyncFolder).mockResolvedValue(chosen);
    vi.mocked(api.protectWindow).mockClear();
    const second = renderSection();
    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    expect(await screen.findByText(RECOVERY_KEY)).toBeTruthy();
    second.unmount();
    expect(held()).toBe(0);
  });

  it("says folder stays plain", async () => {
    // The credential store does not work on this PC.
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: FOLDER, recovery_key: null, no_keyring: true });
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(null).mockResolvedValue({ ...OPEN, encryption: "plain" });
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    expect(await screen.findByText(/credential store does not work on this PC/)).toBeTruthy();
  });

  it("lets go of left pick", async () => {
    // An earlier pick that stopped halfway kept a key for a drive.
    const left = "Vaultime still keeps the key of an earlier pick of the sync folder that stopped halfway, G:\\Stick.";
    vi.mocked(api.getSyncFolder).mockResolvedValue(null);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.setSyncFolder)
      .mockRejectedValueOnce({ kind: "pick_left", message: left })
      .mockResolvedValue({ folder: FOLDER, recovery_key: null, no_keyring: false });
    vi.mocked(api.letGoOfSyncFolderPick).mockClear();
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Choose/ }));
    // Said once, beside Let it go and choose.
    expect(await screen.findByText(left)).toBeTruthy();
    expect(screen.getAllByText(left)).toHaveLength(1);
    expect(screen.getByText("Not set")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Let it go and choose" }));
    expect(await screen.findByText(FOLDER)).toBeTruthy();
    expect(api.letGoOfSyncFolderPick).toHaveBeenCalledOnce();
    expect(api.setSyncFolder).toHaveBeenLastCalledWith("D:\\Dropbox");
    expect(screen.queryByText(left)).toBeNull();
  });

  it("explains a locked folder", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    const { unmount } = renderSection();
    expect(await screen.findByText(/Another PC encrypted the backups in this folder/)).toBeTruthy();
    unmount();

    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked", key_damaged: true }));
    const damaged = renderSection();
    expect(await screen.findByText(/credential store is damaged/)).toBeTruthy();
    damaged.unmount();

    vi.mocked(api.syncFolderKeyState).mockResolvedValue({ ...OPEN, encryption: "locked", kept_key: "missing" });
    const missing = renderSection();
    expect(await screen.findByText(/does not give the key of the sync folder, which this PC kept/)).toBeTruthy();
    missing.unmount();

    vi.mocked(api.syncFolderKeyState).mockResolvedValue({
      ...OPEN,
      encryption: "locked",
      key_damaged: true,
      kept_key: "emptied",
    });
    const emptied = renderSection();
    expect(await screen.findByText(/kept the key of the sync folder, which holds no key file/)).toBeTruthy();
    emptied.unmount();

    // A key file a choice here left opens with no way in.
    vi.mocked(api.syncFolderKeyState).mockResolvedValue({ ...OPEN, encryption: "locked", kept_key: "left_pick" });
    const left = renderSection();
    expect(await screen.findByText(/recovery key never showed/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Type a code" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Use the recovery key" })).toBeNull();
    left.unmount();

    vi.mocked(api.syncFolderKeyState)
      .mockResolvedValueOnce(keyState({ encryption: "keyring_locked" }))
      .mockResolvedValue(OPEN);
    renderSection();
    expect(await screen.findByText(/once the system's keyring is unlocked/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    expect(await screen.findByText("Encrypted. Your PCs share the key.")).toBeTruthy();
    expect(api.unlockSyncFolderKey).toHaveBeenCalledOnce();
  });

  it("keeps Stop without a key", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockRejectedValueOnce("The credential store did not answer.");
    renderSection();

    expect(await screen.findByText(FOLDER)).toBeTruthy();
    expect(screen.getByRole("button", { name: /Stop/ })).toBeTruthy();
    expect(await within(section()).findByText("The credential store did not answer.")).toBeTruthy();
  });

  it("opens with the recovery key", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    let opened = false;
    lockedUntil(() => opened);
    vi.mocked(api.openSyncFolderWithRecoveryKey)
      .mockRejectedValueOnce("That is the recovery key of your cloud account. Type the recovery key of the sync folder.")
      .mockImplementation(async () => {
        opened = true;
      });
    renderSection();

    // The quiet try with the account ends first.
    const use = await screen.findByRole("button", { name: "Use the recovery key" });
    await waitFor(() => expect(use.hasAttribute("disabled")).toBe(false));
    fireEvent.click(use);
    const field = screen.getByLabelText("Recovery key of the sync folder");
    fireEvent.change(field, { target: { value: RECOVERY_KEY } });
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(await screen.findByText(/recovery key of your cloud account/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(await screen.findByText("The folder is open.")).toBeTruthy();
    expect(api.openSyncFolderWithRecoveryKey).toHaveBeenLastCalledWith(RECOVERY_KEY);
    expect(screen.getByText("Encrypted. Your PCs share the key.")).toBeTruthy();
  });

  it("admits a PC by code", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const code = "7KQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
    vi.mocked(api.offerSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    // Asks until the player lets the PC in, however often the dialog looks.
    let answered = false;
    vi.mocked(api.lookAtSyncFolderCode).mockImplementation(async () => ({ code, step: { step: answered ? "done" : "asking" } }));
    vi.mocked(api.letInSyncFolderPc).mockImplementation(async () => {
      answered = true;
      return { code, step: { step: "answered" } };
    });
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    expect(await screen.findByText(code)).toBeTruthy();
    expect(api.protectWindow).toHaveBeenLastCalledWith(true);
    fireEvent.click(await afterLooks(() => screen.getByRole("button", { name: "Let it in" })));
    expect(await screen.findByText("Waiting for the other PC to take the key.")).toBeTruthy();
    expect(await afterLooks(() => screen.getByText("The PC can open the folder now."))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(api.endSyncFolderCode).toHaveBeenCalled());
    vi.useRealTimers();
  });

  it("clears a failed let in", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const code = "7KQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
    vi.mocked(api.offerSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    let answered = false;
    vi.mocked(api.lookAtSyncFolderCode).mockImplementation(async () => ({
      code,
      step: { step: answered ? "answered" : "asking" },
    }));
    const away = "The sync folder D:\\Dropbox does not answer. When its drive or share is away, connect it, then try again.";
    vi.mocked(api.letInSyncFolderPc)
      .mockRejectedValueOnce(away)
      .mockImplementation(async () => {
        answered = true;
        return { code, step: { step: "answered" } };
      });
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    fireEvent.click(await afterLooks(() => screen.getByRole("button", { name: "Let it in" })));
    expect(await screen.findByText(away)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Let it in" }));
    expect(await screen.findByText("Waiting for the other PC to take the key.")).toBeTruthy();
    expect(screen.queryByText(away)).toBeNull();
    expect(screen.queryByRole("button", { name: /Show a new code/ })).toBeNull();
    vi.useRealTimers();
  });

  it("hides code from shared screen", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const code = "7KQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
    vi.mocked(api.offerSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    vi.mocked(api.lookAtSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    // The system cannot keep the window out of screenshots.
    vi.mocked(api.protectWindow).mockResolvedValueOnce(false);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    expect(await screen.findByText(/cannot keep the window out of screenshots, recordings and shared screens, so the code stays hidden/)).toBeTruthy();
    expect(screen.queryByText(code)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show anyway" }));
    expect(screen.getByText(code)).toBeTruthy();
  });

  it("offers one code when drawn twice", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const code = "7KQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
    vi.mocked(api.offerSyncFolderCode).mockClear().mockResolvedValue({ code, step: { step: "waiting" } });
    vi.mocked(api.lookAtSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    renderSection({}, [], true);

    const add = await screen.findByRole("button", { name: "Add a PC" });
    vi.mocked(api.endSyncFolderCode).mockClear();
    fireEvent.click(add);
    expect(await screen.findByText(code)).toBeTruthy();
    expect(api.offerSyncFolderCode).toHaveBeenCalledTimes(1);
    expect(api.endSyncFolderCode).not.toHaveBeenCalled();
  });

  it("shows no code before the hold", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const code = "7KQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
    vi.mocked(api.offerSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    vi.mocked(api.lookAtSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    let hold: (kept: boolean) => void = () => {};
    vi.mocked(api.protectWindow).mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          hold = resolve;
        }),
    );
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    await waitFor(() => expect(api.offerSyncFolderCode).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByText(code)).toBeNull();
    hold(true);
    expect(await screen.findByText(code)).toBeTruthy();
  });

  it("joins with a code", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    let opened = false;
    lockedUntil(() => opened);
    vi.mocked(api.takeSyncFolderCode).mockResolvedValue({ step: "waiting" });
    vi.mocked(api.waitForSyncFolderKey)
      .mockResolvedValueOnce({ step: "waiting" })
      .mockImplementation(async () => {
        opened = true;
        return { step: "done" };
      });
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Type a code" }));
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7kq2-m9xt" } });
    fireEvent.click(screen.getByRole("button", { name: "Join" }));
    expect(await screen.findByText(/Its sync service may take a minute/)).toBeTruthy();
    expect(await afterLooks(() => screen.getByText("The folder is open."))).toBeTruthy();
    expect(api.takeSyncFolderCode).toHaveBeenCalledWith("7kq2-m9xt");
    vi.useRealTimers();
  });

  it("asks again after a refused key", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    let opened = false;
    lockedUntil(() => opened);
    vi.mocked(api.takeSyncFolderCode).mockResolvedValue({ step: "waiting" });
    const refused = "Vaultime cannot keep the key of the sync folder in the system's credential store.";
    vi.mocked(api.waitForSyncFolderKey)
      .mockReset()
      .mockRejectedValueOnce(refused)
      .mockImplementation(async () => {
        opened = true;
        return { step: "done" };
      });
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Type a code" }));
    fireEvent.change(screen.getByLabelText("Code"), { target: { value: "7kq2-m9xt" } });
    fireEvent.click(screen.getByRole("button", { name: "Join" }));
    const again = await afterLooks(() => screen.getByRole("button", { name: "Try again" }));
    expect(screen.getByText(refused)).toBeTruthy();
    // It looks no more until the player asks.
    await act(async () => vi.advanceTimersByTime(3 * SYNC_JOIN_POLL_MS));
    expect(api.waitForSyncFolderKey).toHaveBeenCalledOnce();
    fireEvent.click(again);
    expect(await afterLooks(() => screen.getByText("The folder is open."))).toBeTruthy();
    expect(api.waitForSyncFolderKey).toHaveBeenCalledTimes(2);
    vi.useRealTimers();
  });

  it("says the server keeps no copy", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    const refused = "Your cloud server keeps no copy of this folder's key for your account: it is full.";
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ account_refused: refused }));
    renderSection();

    expect(await screen.findByText(refused)).toBeTruthy();
  });

  it("changes the key", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    vi.mocked(api.changeSyncFolderKey).mockRejectedValueOnce("The key file could not be written.").mockResolvedValue(SHOWN);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Change the key" }));
    expect(screen.getByText(/the old one stops working for new backups/)).toBeTruthy();
    const change = within(screen.getByRole("dialog")).getByRole("button", { name: "Change the key" });
    fireEvent.click(change);
    expect(await screen.findByText("The key file could not be written.")).toBeTruthy();
    fireEvent.click(change);
    expect(await screen.findByText(RECOVERY_KEY)).toBeTruthy();
    expect(screen.getByText(/The earlier recovery key opens no new backups/)).toBeTruthy();
    expect(api.protectWindow).toHaveBeenLastCalledWith(true);
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(await screen.findByText(/The key changed. Open the folder on your other PCs/)).toBeTruthy();
  });

  it("offers a new key until kept", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ recovery_key: "unconfirmed" }));
    renderSection();

    const notice = await screen.findByRole("alert");
    expect(within(notice).getByText(/before you said you keep/)).toBeTruthy();
    fireEvent.click(within(notice).getByRole("button", { name: "Change the key" }));
    expect(screen.getByText(/the old one stops working for new backups/)).toBeTruthy();
  });

  it("opens with the cloud account", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(keyState({ encryption: "locked" })).mockResolvedValue(OPEN);
    vi.mocked(api.openSyncFolderWithAccount).mockResolvedValueOnce(true);
    renderSection();
    expect(await screen.findByText("Opened with your cloud account.")).toBeTruthy();
    expect(screen.getByText("Encrypted. Your PCs share the key.")).toBeTruthy();
  });

  it("waits for a try left running", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    const core = oneTryAtATime();
    const first = renderSection();
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1));

    // The player leaves Settings while the try runs and comes back.
    first.unmount();
    renderSection();
    expect(await screen.findByText(/Asking your cloud account/)).toBeTruthy();
    expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1);
    await core.letGo();
    await afterPolls(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(2));
    await core.letGo();
    expect(await screen.findByText(/with your cloud account once the system's keyring is unlocked/)).toBeTruthy();
    vi.useRealTimers();
  });

  it("counts left try as running", async () => {
    // Waiting merges draw the section again while its try still runs.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(keyState({ encryption: "locked" })).mockResolvedValue(OPEN);
    const core = oneTryAtATime();
    const { wait } = renderSection();
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1));

    // A read from before the try finds no step, and the key opened meanwhile.
    vi.mocked(api.syncFolderStepRuns).mockResolvedValueOnce(null);
    act(() =>
      wait([{ device_id: "laptop", name: "Laptop", backup_id: "b", outcome: "new_key", sessions_added: 0, sessions_grown: 0 }]),
    );
    expect(await screen.findByText("Encrypted. Your PCs share the key.")).toBeTruthy();
    expect(screen.getByText(/Asking your cloud account/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop" }).hasAttribute("disabled")).toBe(true);
    core.atFolder();
    await afterPolls(() => expect(screen.getByText("A step on the sync folder is still running.")).toBeTruthy());
    await core.letGo();
    await afterPolls(() => expect(screen.queryByText(/sync folder is still running/)).toBeNull());
    expect(screen.getByRole("button", { name: "Stop" }).hasAttribute("disabled")).toBe(false);
    vi.useRealTimers();
  });

  it("holds steps while account tries", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    const core = oneTryAtATime();
    renderSection();

    const use = await screen.findByRole("button", { name: "Use the recovery key" });
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1));
    expect(screen.getByText(/Asking your cloud account/)).toBeTruthy();
    expect(use.hasAttribute("disabled")).toBe(true);
    expect(screen.getByRole("button", { name: "Stop" }).hasAttribute("disabled")).toBe(true);
    // Merge and Restore are no steps, which the try holds back.
    expect(screen.getByRole("button", { name: /Merge/ }).hasAttribute("disabled")).toBe(false);
    expect(screen.getByRole("button", { name: /Restore/ }).hasAttribute("disabled")).toBe(false);
    await core.letGo();
    await waitFor(() => expect(use.hasAttribute("disabled")).toBe(false));
  });

  it("counts a step its dialog left", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    vi.mocked(api.changeSyncFolderKey).mockReturnValueOnce(new Promise(() => {}));
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Change the key" }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Change the key" }));
    await waitFor(() => expect(api.changeSyncFolderKey).toHaveBeenCalled());
    // The player closes the dialog while the change runs in the core.
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("A step on the sync folder is still running.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop" }).hasAttribute("disabled")).toBe(true);
  });

  it("times no folder picker", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    let picked: (folder: string) => void = () => {};
    vi.mocked(openDialog).mockReturnValueOnce(
      new Promise((resolve) => {
        picked = resolve;
      }),
    );
    vi.mocked(api.setSyncFolder).mockReturnValueOnce(new Promise(() => {}));
    renderSection();

    // The player looks for a folder for a while, and then the pick waits.
    fireEvent.click(await screen.findByRole("button", { name: "Change" }));
    await act(async () => vi.advanceTimersByTime(SYNC_FOLDER_WAIT_MS));
    await act(async () => picked("E:\\Nas"));
    await waitFor(() => expect(api.setSyncFolder).toHaveBeenCalledWith("E:\\Nas"));
    await act(async () => vi.advanceTimersByTime(SYNC_FOLDER_WAIT_MS / 2));
    expect(screen.queryByText(/has not answered for a while/)).toBeNull();
    await act(async () => vi.advanceTimersByTime(SYNC_FOLDER_WAIT_MS / 2));
    expect(screen.getByText(/has not answered for a while/)).toBeTruthy();
    vi.useRealTimers();
  });

  it("times no keyring prompt", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const code = "7KQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G";
    vi.mocked(api.lookAtSyncFolderCode).mockResolvedValue({ code, step: { step: "waiting" } });
    // The keyring asks for a while, as would the step's own read of the key.
    let answered: () => void = () => {};
    vi.mocked(api.unlockSyncFolderKey).mockReturnValueOnce(
      new Promise<void>((resolve) => {
        answered = resolve;
      }),
    );
    vi.mocked(api.offerSyncFolderCode).mockClear().mockReturnValueOnce(new Promise(() => {}));
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    await act(async () => vi.advanceTimersByTime(2 * SYNC_FOLDER_WAIT_MS));
    expect(screen.queryByText(/has not answered for a while/)).toBeNull();
    expect(api.offerSyncFolderCode).not.toHaveBeenCalled();
    await act(async () => answered());
    await waitFor(() => expect(api.offerSyncFolderCode).toHaveBeenCalledOnce());
    vi.useRealTimers();
  });

  it("dismissed prompt ends step", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    const locked = "The credential store is locked.";
    vi.mocked(api.unlockSyncFolderKey).mockRejectedValueOnce({ kind: "locked", message: locked });
    vi.mocked(api.offerSyncFolderCode).mockClear();
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    expect(await screen.findByText(locked)).toBeTruthy();
    expect(api.offerSyncFolderCode).not.toHaveBeenCalled();
  });

  it("times no account server", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    vi.mocked(api.openSyncFolderWithAccount).mockReturnValueOnce(new Promise(() => {}));
    renderSection();

    // The quiet try waits for a server that does not answer.
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalled());
    await act(async () => vi.advanceTimersByTime(2 * SYNC_FOLDER_WAIT_MS));
    expect(screen.queryByText(/has not answered for a while/)).toBeNull();
    expect(screen.getByText(/Asking your cloud account/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop" }).hasAttribute("disabled")).toBe(true);
    vi.useRealTimers();
  });

  it("times the try at the folder", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    vi.mocked(api.openSyncFolderWithAccount).mockReturnValueOnce(new Promise(() => {}));
    // The try got its copy and waits for the folder.
    vi.mocked(api.syncFolderStepRuns).mockResolvedValueOnce(null).mockResolvedValue("folder");
    renderSection();

    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalled());
    await afterPolls(() => expect(screen.queryByText(/Asking your cloud account/)).toBeNull());
    await act(async () => vi.advanceTimersByTime(SYNC_FOLDER_WAIT_MS));
    expect(screen.getByText(/has not answered for a while/)).toBeTruthy();
    vi.useRealTimers();
  });

  it("reads again after empty try", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    let opened = false;
    lockedUntil(() => opened);
    // A copy in the background took the key while the try asked.
    vi.mocked(api.openSyncFolderWithAccount).mockImplementationOnce(async () => {
      opened = true;
      return false;
    });
    renderSection();

    expect(await screen.findByText("Encrypted. Your PCs share the key.")).toBeTruthy();
    expect(screen.queryByText("Opened with your cloud account.")).toBeNull();
  });

  it("reads again after left try", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    let [running, opened] = [false, false];
    let release: () => void = () => {};
    vi.mocked(api.syncFolderKeyState).mockImplementation(async () => (opened ? OPEN : keyState({ encryption: "locked" })));
    // The second section's first look crossed the first try's start.
    vi.mocked(api.syncFolderStepRuns)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(null)
      .mockImplementation(async () => (running ? "folder" : null));
    vi.mocked(api.openSyncFolderWithAccount)
      .mockClear()
      .mockImplementation(async () => {
        if (running) throw "Another sync folder step is still running. Try again once it is done.";
        running = true;
        await new Promise<void>((resolve) => {
          release = resolve;
        });
        [running, opened] = [false, true];
        return true;
      });
    const first = renderSection();
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1));

    // The player leaves Settings while the try runs and comes back.
    first.unmount();
    renderSection();
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("A step on the sync folder is still running.")).toBeTruthy();
    await act(async () => release());
    await afterPolls(() => expect(screen.getByText("Encrypted. Your PCs share the key.")).toBeTruthy());
    vi.useRealTimers();
  });

  it("ends code offered after close", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    let offered: (offer: JoinOffer) => void = () => {};
    vi.mocked(api.offerSyncFolderCode).mockReturnValueOnce(
      new Promise((resolve) => {
        offered = resolve;
      }),
    );
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Add a PC" }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    vi.mocked(api.endSyncFolderCode).mockClear();
    await act(async () => offered({ code: "7KQ2 M9XT", step: { step: "waiting" } }));
    await waitFor(() => expect(api.endSyncFolderCode).toHaveBeenCalled());
  });

  it("forgets previous folder key", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState)
      .mockResolvedValueOnce(keyState({ encryption: "locked" }))
      .mockReturnValue(new Promise(() => {}));
    vi.mocked(api.openSyncFolderWithAccount).mockClear().mockResolvedValue(false);
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: "E:\\Nas\\Vaultime", recovery_key: null, no_keyring: false });
    renderSection();
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1));

    // The key state of the folder before never counts for the one picked.
    fireEvent.click(await screen.findByRole("button", { name: "Change" }));
    await waitFor(() => expect(api.setSyncFolder).toHaveBeenCalled());
    await act(async () => {});
    expect(api.openSyncFolderWithAccount).toHaveBeenCalledTimes(1);
  });

  it("says when a change waits long", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    vi.mocked(api.changeSyncFolderKey).mockReturnValueOnce(new Promise(() => {}));
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Change the key" }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Change the key" }));
    await act(async () => vi.advanceTimersByTime(SYNC_FOLDER_WAIT_MS));
    expect(within(screen.getByRole("dialog")).getByText(/has not answered for a while/)).toBeTruthy();
    vi.useRealTimers();
  });

  it("says when a step waits long", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    vi.mocked(api.setSyncFolder).mockReturnValueOnce(new Promise(() => {}));
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
    await waitFor(() => expect(api.setSyncFolder).toHaveBeenCalledWith(null));
    expect(screen.queryByText(/has not answered for a while/)).toBeNull();
    await act(async () => vi.advanceTimersByTime(SYNC_FOLDER_WAIT_MS));
    expect(screen.getByText(/has not answered for a while/)).toBeTruthy();
    vi.useRealTimers();
  });

  it("skips the account copy", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    vi.mocked(api.cloudAccount).mockResolvedValueOnce({ server: "https://cloud.example", username: "anna", account_id: "a1" });
    vi.mocked(api.cloudDevices).mockResolvedValueOnce([
      { id: "1", client_device_id: "c1", device_name: "Desktop", platform: "windows", app_version: "0.8.0", registered_at: "", last_seen_at: "", this_device: true },
      { id: "2", client_device_id: "c2", device_name: "Laptop", platform: "linux", app_version: "0.8.0", registered_at: "", last_seen_at: "", this_device: false },
    ]);
    vi.mocked(api.changeSyncFolderKey).mockResolvedValue(SHOWN);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Change the key" }));
    const tick = await screen.findByRole("checkbox", { name: /PCs signed in to anna take the new key by themselves: Laptop\./ });
    fireEvent.click(tick);
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Change the key" }));
    expect(await screen.findByText(RECOVERY_KEY)).toBeTruthy();
    expect(api.changeSyncFolderKey).toHaveBeenLastCalledWith(false);
  });

  it("asks the keyring on a click", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(keyState({ encryption: "locked" })).mockResolvedValue(OPEN);
    vi.mocked(api.openSyncFolderWithAccount)
      .mockClear()
      .mockRejectedValueOnce({ kind: "locked", message: "The credential store is locked." })
      .mockResolvedValueOnce(true);
    renderSection();

    expect(await screen.findByText(/with your cloud account once the system's keyring is unlocked/)).toBeTruthy();
    expect(api.openSyncFolderWithAccount).toHaveBeenCalledWith(false);
    vi.mocked(api.cloudAccount).mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    expect(await screen.findByText("Opened with your cloud account.")).toBeTruthy();
    expect(api.openSyncFolderWithAccount).toHaveBeenLastCalledWith(true);
    // The keyring asks before the step, whose time counts only after.
    expect(api.cloudAccount).toHaveBeenCalledWith(true);
    expect(vi.mocked(api.cloudAccount).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(api.openSyncFolderWithAccount).mock.invocationCallOrder.at(-1) ?? 0,
    );
    expect(api.unlockSyncFolderKey).not.toHaveBeenCalled();
  });

  it("keeps Unlock after a dismissed prompt", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    const locked = { kind: "locked", message: "The credential store is locked." };
    vi.mocked(api.openSyncFolderWithAccount).mockRejectedValue(locked);
    vi.mocked(api.cloudAccount).mockClear().mockRejectedValueOnce(locked);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(api.cloudAccount).toHaveBeenCalledWith(true));
    await waitFor(() => expect(screen.getByRole("button", { name: "Unlock" }).hasAttribute("disabled")).toBe(false));
    expect(api.openSyncFolderWithAccount).toHaveBeenCalledOnce();
  });

  it("reads again after a failed unlock", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "locked" }));
    vi.mocked(api.openSyncFolderWithAccount)
      .mockRejectedValueOnce({ kind: "locked", message: "The credential store is locked." })
      .mockRejectedValueOnce("Another sync folder step is still running. Try again once it is done.");
    // A step another dialog left runs when the player unlocks.
    vi.mocked(api.syncFolderStepRuns).mockResolvedValueOnce(null).mockResolvedValue("folder");
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Unlock" }));
    expect(await screen.findByText("A step on the sync folder is still running.")).toBeTruthy();
  });

  it("keeps its try when merges change", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValueOnce([]).mockResolvedValue([pc("laptop", "Laptop")]);
    let [running, opened] = [false, false];
    let release: () => void = () => {};
    lockedUntil(() => opened);
    vi.mocked(api.syncFolderStepRuns).mockImplementation(async () => (running ? "account" : null));
    vi.mocked(api.openSyncFolderWithAccount).mockImplementation(async () => {
      running = true;
      await new Promise<void>((resolve) => {
        release = resolve;
      });
      [running, opened] = [false, true];
      return true;
    });
    const { wait } = renderSection();
    await waitFor(() => expect(api.openSyncFolderWithAccount).toHaveBeenCalledOnce());

    // A merge comes to wait while the try asks the account, and the section
    // reads the folder again.
    act(() =>
      wait([{ device_id: "laptop", name: "Laptop", backup_id: "b", outcome: "new_key", sessions_added: 0, sessions_grown: 0 }]),
    );
    expect(await screen.findByRole("button", { name: /Restore/ })).toBeTruthy();
    await act(async () => release());
    expect(await screen.findByText("Opened with your cloud account.")).toBeTruthy();
    expect(api.openSyncFolderWithAccount).toHaveBeenCalledOnce();
  });

  it("stops copying behind a change", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "behind", changed_by: "Laptop" }));
    const { unmount } = renderSection();
    expect(await screen.findByText(/The key of the sync folder changed on Laptop/)).toBeTruthy();
    expect(screen.getByText(/Backups of this PC wait meanwhile/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Type a code" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Use the recovery key" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Change the key" })).toBeNull();
    unmount();

    vi.mocked(api.syncFolderKeyState).mockResolvedValue(keyState({ encryption: "behind", changed_by: "Laptop", changed_here: true }));
    const again = renderSection();
    expect(await screen.findByText(/says this PC changed the key, which it did not/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Change the key" })).toBeTruthy();
    again.unmount();

    vi.mocked(api.syncFolderKeyState).mockResolvedValue(
      keyState({ encryption: "open", forged: ["000002-ab.json"], unread: 2 }),
    );
    renderSection();
    expect(await screen.findByText(/no PC with the key wrote: 000002-ab.json/)).toBeTruthy();
    expect(screen.getByText(/The backups of two PCs in the folder use a key this PC lacks/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Type a code" })).toBeTruthy();
  });

  it("encrypts a plain folder", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { storage: "plain" })]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValueOnce(keyState({ encryption: "plain" })).mockResolvedValue(OPEN);
    vi.mocked(api.encryptSyncFolder).mockResolvedValue(SHOWN);
    renderSection();

    expect(await screen.findByText(/not encrypted yet. Anyone who can open the folder can read them/)).toBeTruthy();
    expect(screen.queryByText(/Update Vaultime on it/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Encrypt" }));
    expect(await screen.findByText(RECOVERY_KEY)).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(await screen.findByText(/The folder is encrypted/)).toBeTruthy();
    expect(screen.getByText(/Not encrypted. Update Vaultime on it./)).toBeTruthy();
  });

  it("deletes plain backups of others", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs)
      .mockResolvedValueOnce([pc("deck", "Steam Deck", { storage: "plain" })])
      .mockResolvedValue([]);
    vi.mocked(api.syncFolderKeyState).mockResolvedValue(OPEN);
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: "Delete Steam Deck" }));
    expect(screen.getByText(/The backups of Steam Deck in the sync folder are not encrypted/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Delete backups" }));
    expect(await screen.findByText("The plain backups went from the folder.")).toBeTruthy();
    expect(api.deleteSyncFolderPlainBackups).toHaveBeenCalledWith("deck");
  });

  it("says why away folder fails", async () => {
    // A folder that is away does not read as one without backups.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockRejectedValue("The sync folder is not there right now.");
    renderSection();

    expect(await screen.findByText("The sync folder is not there right now.")).toBeTruthy();
    expect(screen.getByText(FOLDER)).toBeTruthy();
    expect(screen.queryByText("No backups in the folder yet.")).toBeNull();
  });

  it("shows why backup missed folder", async () => {
    // The newest backup of this PC shows its problem beside the others.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    const problem = "The newest backup of this PC did not reach the sync folder: the disk is full.";
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([
      pc("desktop", "Desktop", { this_pc: true, problem }),
      pc("laptop", "Laptop"),
    ]);
    renderSection();

    expect(await screen.findByText(problem)).toBeTruthy();
    expect(screen.getByText("Desktop, this PC")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Merge Laptop" })).toBeTruthy();
  });

  it("offers merge without own backup", async () => {
    // This PC has no backup in the folder yet, but the others still merge.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    const problem = "The newest backup of this PC did not reach the sync folder: the folder is read-only.";
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { problem })]);
    renderSection();

    expect(await screen.findByText(problem)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Merge Laptop" })).toBeTruthy();
  });

  it("says automatic backups are off", async () => {
    // No new backup reaches the folder meanwhile.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([]);
    renderSection({ [SETTINGS.autoBackup.key]: "false" });

    const notice = await screen.findByText(/Automatic backups are off/);
    // The steps the player takes copy a backup all the same.
    expect(notice.textContent).toContain("only when you choose, encrypt or open the folder or change its key here.");
    expect(screen.getByText("No backups in the folder yet.")).toBeTruthy();
  });

  it("first merge goes through player", async () => {
    // A PC merged before with nothing newer offers no merge.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([
      pc("laptop", "Laptop", { merged_before: true, newer: false }),
      pc("deck", "Steam Deck"),
    ]);
    vi.mocked(api.previewSyncMerge).mockRejectedValue(new Error("still syncing"));
    renderSection();

    const merges = await screen.findAllByRole("button", { name: /Merge/ });
    expect(merges).toHaveLength(1);
    fireEvent.click(merges[0]);
    await waitFor(() => expect(api.previewSyncMerge).toHaveBeenCalledWith("deck"));
  });

  it("offers merge of waiting backup", async () => {
    // The PC was merged before, and its newest backup waits for the player.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { merged_before: true })]);
    const waits: AutoMerge = {
      device_id: "laptop",
      name: "Laptop",
      backup_id: "laptop-backup",
      outcome: "new_key",
      sessions_added: 0,
      sessions_grown: 0,
    };
    renderSection({}, [waits]);

    expect(await screen.findByText(/brings a key this PC does not know yet/)).toBeTruthy();
    expect(screen.getByRole("button", { name: /Merge/ })).toBeTruthy();
  });

  it("reads again for waiting backup", async () => {
    // A newer backup of a merged PC now waits for the player.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs)
      .mockResolvedValueOnce([pc("laptop", "Laptop", { merged_before: true, newer: false })])
      .mockResolvedValue([pc("laptop", "Laptop", { merged_before: true, backup_id: "laptop-newer" })]);
    const { wait } = renderSection();
    expect(await screen.findByRole("button", { name: "Restore Laptop" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Merge/ })).toBeNull();

    act(() =>
      wait([
        {
          device_id: "laptop",
          name: "Laptop",
          backup_id: "laptop-newer",
          outcome: "new_key",
          sessions_added: 0,
          sessions_grown: 0,
        },
      ]),
    );
    expect(await screen.findByRole("button", { name: "Merge Laptop" })).toBeTruthy();
    expect(screen.getByText(/brings a key this PC does not know yet/)).toBeTruthy();
  });

  it("hand merge ends the wait", async () => {
    // The waiting backup is the one the player already merged.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { merged_before: true, newer: false })]);
    const waits: AutoMerge = {
      device_id: "laptop",
      name: "Laptop",
      backup_id: "laptop-backup",
      outcome: "new_key",
      sessions_added: 0,
      sessions_grown: 0,
    };
    renderSection({}, [waits]);

    // The row's buttons name its PC.
    expect(await screen.findByRole("button", { name: "Restore Laptop" })).toBeTruthy();
    expect(screen.queryByText(/brings a key this PC does not know yet/)).toBeNull();
    expect(screen.queryByRole("button", { name: /Merge/ })).toBeNull();
  });

  it("restore takes over offered PC", async () => {
    // The preview offers to continue as the PC of the backup.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    vi.mocked(api.restoreSyncBackup).mockResolvedValue(laptopBackup());
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Replace with this backup/ }));
    await screen.findByText("Backup restored. This PC continues as Laptop.");
    expect(api.inspectSyncBackup).toHaveBeenCalledWith("laptop");
    expect(api.restoreSyncBackup).toHaveBeenCalledWith("laptop", true);
  });

  it("releases preview copy on exit", async () => {
    // Every way out counts: another preview, Cancel, a merge, Stop and closing.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("deck", "Steam Deck"), pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    vi.mocked(api.previewSyncMerge).mockRejectedValue(new Error("still syncing"));
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: null, recovery_key: null, no_keyring: false });
    const { unmount } = renderSection();
    const [deckRestore, laptopRestore] = await screen.findAllByRole("button", { name: /Restore/ });
    const discarded = () => vi.mocked(api.discardSyncMerge).mock.calls.map(([id]) => id);
    const preview = () => screen.findByRole("button", { name: /Replace with this backup/ });

    fireEvent.click(laptopRestore);
    await preview();
    fireEvent.click(deckRestore);
    await waitFor(() => expect(discarded()).toEqual(["laptop"]));
    await preview();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(discarded()).toEqual(["laptop", "deck"]));

    fireEvent.click(laptopRestore);
    await preview();
    fireEvent.click(screen.getAllByRole("button", { name: /Merge/ })[0]);
    await waitFor(() => expect(discarded()).toEqual(["laptop", "deck", "laptop"]));
    await waitFor(() => expect(api.previewSyncMerge).toHaveBeenCalledWith("deck"));

    fireEvent.click(laptopRestore);
    await preview();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await screen.findByText("Not set");
    expect(discarded()).toEqual(["laptop", "deck", "laptop", "laptop"]);
    unmount();
    expect(discarded()).toHaveLength(4);
  });

  it("says when letting go fails", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    vi.mocked(api.discardSyncMerge).mockRejectedValueOnce(new Error("Vaultime could not remove the copy"));
    renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    await screen.findByRole("button", { name: /Replace with this backup/ });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await within(section()).findByText("Vaultime could not remove the copy")).toBeTruthy();
  });

  it("releases open preview on close", async () => {
    // Settings closes while the restore preview shows.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    vi.mocked(api.inspectSyncBackup).mockResolvedValue(laptopBackup());
    const { unmount } = renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    await screen.findByRole("button", { name: /Replace with this backup/ });
    expect(api.discardSyncMerge).not.toHaveBeenCalled();
    unmount();
    expect(api.discardSyncMerge).toHaveBeenCalledWith("laptop");
  });

  it("releases late preview copy", async () => {
    // The preview comes only after Settings closed.
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop")]);
    let inspected: (summary: LocalBackupSummary) => void = () => {};
    vi.mocked(api.inspectSyncBackup).mockReturnValueOnce(new Promise((resolve) => (inspected = resolve)));
    const { unmount } = renderSection();

    fireEvent.click(await screen.findByRole("button", { name: /Restore/ }));
    unmount();
    expect(api.discardSyncMerge).not.toHaveBeenCalled();
    await act(async () => inspected(laptopBackup()));
    expect(api.discardSyncMerge).toHaveBeenCalledWith("laptop");
  });

  it("stop leaves backups in folder", async () => {
    vi.mocked(api.getSyncFolder).mockResolvedValue(FOLDER);
    vi.mocked(api.listSyncFolderPcs).mockResolvedValue([pc("laptop", "Laptop", { merged_before: true, newer: false })]);
    vi.mocked(api.setSyncFolder).mockResolvedValue({ folder: null, recovery_key: null, no_keyring: false });
    renderSection();

    expect(await screen.findByText(/Merged\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(await screen.findByText(/The backups stay in the folder/)).toBeTruthy();
    expect(api.setSyncFolder).toHaveBeenCalledWith(null);
    expect(screen.getByText("Not set")).toBeTruthy();
  });
});
