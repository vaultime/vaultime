// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The cloud of this PC outside React: what the pages show of it, and every
// call to the core, which keeps the sign-in and the keys. The calls are
// bound once, so pages and effects can depend on them.

import { info, PHONE, warn } from "@/lib/platform";
import { SETTINGS, type SaveSetting } from "@/lib/settings";
import {
  allowServer,
  checkCloudServer,
  cloudAccount,
  cloudApproveLink,
  cloudBackUpIfDue,
  cloudBackups,
  cloudChangePassword,
  cloudClaimLink,
  cloudCloseLink,
  cloudDeleteAccount,
  cloudDeleteBackup,
  cloudDescribeDevice,
  cloudDevices,
  cloudJoinLink,
  cloudLinkStatus,
  cloudMerge,
  cloudMergeDue,
  cloudMoveOldAccount,
  cloudNewRecoveryKey,
  cloudFinish,
  cloudFinishQuietly,
  cloudOldAccount,
  cloudOpenLink,
  cloudPending,
  cloudPcs,
  cloudPreviewMerge,
  cloudReclaimPc,
  cloudRecover,
  cloudRemoveDevice,
  cloudRestore,
  cloudSignIn,
  cloudSignOut,
  cloudSignUp,
  cloudStorage,
  cloudUpload,
  discardCloudMerge as discardCloudMergeCommand,
  isDevelopmentBuild,
  mayReachServer,
  protectWindow,
  trustServerCertificate,
} from "@/lib/tauri";
import type { AutoMerge, CloudAccount, CloudServerInfo, GameChoice, OldAccount, PendingStep, ShownKey } from "@/lib/types";
import { coreErrorKind, describeError, logFailure, refusedCertificate } from "@/lib/utils";
import { holdProtection } from "@/lib/window-protection";

/**
 * Why a phone cannot reach its server at home, which Android 17 lets only
 * time out until the player allows Nearby devices: not asked yet, or refused.
 */
export type HomeNetwork = "ask" | "refused";

/** The error of a call to a server at home that Android would let only time out. */
const HOME_NETWORK_REFUSED = "Android keeps Vaultime from your server at home until you allow Nearby devices for it.";

/** A server whose own certificate the player may trust once they compared its fingerprint. */
export interface UntrustedServer {
  /** As the player typed it. */
  address: string;
  fingerprint: string;
  /** Whether the player trusted another certificate for the address before. */
  changed: boolean;
}

/** A recovery key to show once, and whether it replaced the account's earlier one. */
export interface ShownRecoveryKey {
  key: string;
  replaced: boolean;
  /** Why the window is not kept out of screenshots, so the key stays hidden until the player shows it, or null. */
  exposed: string | null;
}

/** What the pages show of the cloud. */
export interface CloudState {
  /** Until the kept sign-in was read at start. */
  bootstrapping: boolean;
  /** The account this PC is signed in to. */
  account: CloudAccount | null;
  /** An account of 0.7 this PC is still signed in to, which moves with a new password. */
  oldAccount: OldAccount | null;
  /** A step of the sign-in whose answer got lost, which Finish sends again, until it is done or left. */
  pending: PendingStep | null;
  /** The server to sign in to, checked, while this PC is signed out. */
  server: CloudServerInfo | null;
  /** Why the server refused this PC's backup as another install backs up as it, until one works. */
  writerMoved: string | null;
  /** Whether a signed in device uploads its backups by itself, as the switch shows it. */
  autoBackup: boolean;
  /** Why the last automatic backup failed, until one succeeds. */
  autoBackupError: string | null;
  /** Why the last automatic merge from the cloud failed, until one succeeds. */
  autoMergeError: string | null;
  /** Counts the automatic backups this run uploaded, so a list of backups on screen reads again. */
  autoUploads: number;
  /** Whether the sign-in ended while this PC used it, until it signs in again or the player signs out. */
  signInEnded: boolean;
  /** Newer backups of PCs merged before that did not come in by themselves, as they need the player. */
  waitingMerges: AutoMerge[];
  /** Kept here until the player says they saved it, so leaving the Cloud page never loses it. */
  recoveryKey: ShownRecoveryKey | null;
  /** On a phone, why its server at home is out of reach, until it is in reach. */
  homeNetwork: HomeNetwork | null;
  /** The server of the last Connect, when it showed a certificate of its own. */
  untrusted: UntrustedServer | null;
  /** Whether the credential store keeps the sign-in locked to reads that never ask, until the player unlocks it. */
  locked: boolean;
}

/** The settings the cloud starts from and saves to. */
export interface CloudSettings {
  save: SaveSetting;
  /** The server of the last sign-in. */
  server: string | null;
  autoBackup: boolean;
}

export class CloudStore {
  private state: CloudState;
  private readonly listeners = new Set<() => void>();
  private readonly save: SaveSetting;
  /** The server of the last sign-in, as saved. */
  private savedServer: string | null;
  // Counts server checks, so one that finishes after a newer one or a change
  // of server is dropped.
  private serverChecks = 0;
  /** The cloud check that runs, which a timer or the page joins. */
  private cloudCheck: Promise<void> | null = null;
  /** Whether a check was asked for while one ran, which then checks once more. */
  private checkAgain = false;
  // Counts sign-ins and sign-outs, so an answer about the account before is dropped.
  private generation = 0;
  private reconnected = false;
  private started = false;
  /** What the last start was given, for a start again once the store was unlocked. */
  private startedWith: [decided: boolean | null, settingsRead: boolean] = [null, false];
  /** Counts the reads of the sign-in in front, so a start that found the store locked meanwhile reads again. */
  private signInReads = 0;

  constructor(settings: CloudSettings) {
    this.save = settings.save;
    this.savedServer = settings.server;
    this.state = {
      bootstrapping: true,
      account: null,
      oldAccount: null,
      pending: null,
      server: null,
      writerMoved: null,
      autoBackup: settings.autoBackup,
      autoBackupError: null,
      autoMergeError: null,
      autoUploads: 0,
      signInEnded: false,
      waitingMerges: [],
      recoveryKey: null,
      homeNetwork: null,
      untrusted: null,
      locked: false,
    };
  }

  readonly getState = (): CloudState => this.state;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private set(change: Partial<CloudState>) {
    const keys = Object.keys(change) as (keyof CloudState)[];
    if (keys.every((key) => Object.is(this.state[key], change[key]))) return;
    this.state = { ...this.state, ...change };
    for (const listener of this.listeners) listener();
  }

  /** Applies `change` only while the account of `generation` is still the one shown. */
  private setFor(generation: number, change: Partial<CloudState>) {
    if (generation === this.generation) this.set(change);
  }

  /**
   * Reads the kept sign-in once. `decided` is the cloud backup setting, null
   * on PCs from before the switch until this decides. Turned off, this PC
   * never reads a sign-in.
   */
  readonly start = async (decided: boolean | null, settingsRead: boolean): Promise<void> => {
    this.startedWith = [decided, settingsRead];
    if (decided === false || this.started) return;
    this.started = true;

    const generation = this.generation;
    const reads = this.signInReads;
    let read = true;
    let locked = false;
    const unread = (error: unknown) => {
      read = false;
      locked ||= coreErrorKind(error) === "locked";
      return null;
    };
    const [account, oldAccount, pending] = await Promise.all([
      cloudAccount().catch(unread),
      cloudOldAccount().catch(unread),
      cloudPending().catch(unread),
    ]);
    // The core read the sign-in in front while these waited, so it holds it now.
    if (locked && reads !== this.signInReads) {
      this.started = false;
      return this.start(decided, settingsRead);
    }
    const signedIn = account !== null || oldAccount !== null || pending !== null;
    // A PC that never decided keeps cloud backup only while it is signed in.
    // Turning it off takes a credential store and settings that could be
    // read, so a locked store at login decides nothing for good. A
    // development build keeps a sign-in of its own, so it decides nothing.
    if (
      decided === null &&
      (signedIn || (read && settingsRead)) &&
      !(await isDevelopmentBuild().catch(() => true))
    ) {
      await this.save(SETTINGS.cloudBackup, signedIn).catch(logFailure("deciding whether this PC uses cloud backup"));
    }
    // A store locked to reads that never ask starts again once the player unlocked it.
    if (locked) this.started = false;
    // A sign-in that finished meanwhile knows better.
    this.setFor(generation, { account, oldAccount, pending, locked });
    this.set({ bootstrapping: false });
    // A signed-in PC's checks take up a change of its account.
    if (pending && !account && !locked) await this.finishQuietly();
  };

  /** Reads the sign-in as the player asked, which lets a locked credential store ask to be unlocked. */
  readonly unlock = async () => {
    await cloudAccount(true);
    await this.signInRead();
  };

  /** Reads the account again once the core read the sign-in as the player asked, if the store kept it locked. */
  readonly signInRead = async () => {
    this.signInReads += 1;
    if (!this.state.locked) return;
    this.set({ locked: false });
    if (!this.started) {
      await this.start(...this.startedWith);
    } else {
      await this.readAccount();
      void this.checkCloud();
    }
  };

  /** Reads again which account this PC is signed in to, after the core changed it. */
  private async readAccount() {
    const generation = this.generation;
    const [account, oldAccount, pending] = await Promise.all([cloudAccount(), cloudOldAccount(), cloudPending()]);
    this.setFor(generation, { account, oldAccount, pending });
  }

  /**
   * Runs a call through this PC's sign-in. A sign-in the server ended is gone
   * from the core, and a refusal because another install backs up as this PC
   * waits for the player.
   */
  private async signedIn<T>(work: () => Promise<T>): Promise<T> {
    const generation = this.generation;
    if (!(await this.reachable(this.state.account?.server, false))) throw new Error(HOME_NETWORK_REFUSED);
    try {
      return await work();
    } catch (error) {
      const kind = coreErrorKind(error);
      if (kind === "locked") this.set({ locked: true });
      if (kind === "signed_out") {
        if (this.state.account) this.setFor(generation, { signInEnded: true });
        void this.readAccount().catch(logFailure("reading the cloud sign-in again"));
      }
      if (kind === "writer_moved") this.setFor(generation, { writerMoved: describeError(error) });
      throw error;
    }
  }

  /**
   * Brings in the newer backups of the devices merged here before, then
   * uploads this device's backup when it is due and something changed,
   * which the core decides. One asked for while a check runs joins it and
   * has it check once more after.
   */
  readonly checkCloud = () => {
    if (this.cloudCheck) {
      this.checkAgain = true;
      return this.cloudCheck;
    }
    this.cloudCheck = this.runCloudChecks();
    return this.cloudCheck;
  };

  /**
   * Checks again for an account that signed in meanwhile, as its first check
   * joined this one, and for a check asked for meanwhile, as the one running
   * may have looked before what it was asked for, like play that settled
   * or a restore.
   */
  private async runCloudChecks() {
    try {
      let again: boolean;
      do {
        const generation = this.generation;
        this.checkAgain = false;
        await this.runCloudCheck();
        again = this.checkAgain || generation !== this.generation;
      } while (again && this.state.account);
    } finally {
      // In the same step as the last look, so no ask joins a check that ended.
      this.cloudCheck = null;
    }
  }

  private async runCloudCheck() {
    // Before merges and backups, which wait for a change of the account.
    if (this.state.pending) await this.finishQuietly();
    const generation = this.generation;
    // The Cloud page asks the player, so nothing fails meanwhile.
    if (!(await this.reachable(this.state.account?.server, false).catch(() => true))) return;
    // Merges first, so the play of the other devices shows at once, and the
    // upload carries it instead of the next one.
    try {
      const done = await this.signedIn(cloudMergeDue);
      const waiting = done.filter((merge) => merge.outcome !== "merged");
      // The same list again keeps the one there, so a check that changed nothing draws nothing.
      if (JSON.stringify(waiting) !== JSON.stringify(this.state.waitingMerges)) {
        this.setFor(generation, { waitingMerges: waiting });
      }
      this.setFor(generation, { autoMergeError: null });
    } catch (error) {
      // The next check tries again, as the automatic backup does.
      this.setFor(generation, { autoMergeError: describeError(error) });
      void warn(`automatic merge from the cloud failed: ${describeError(error)}`);
    }
    if (!this.state.autoBackup || !this.state.account) return;
    try {
      const uploaded = await this.signedIn(cloudBackUpIfDue);
      if (uploaded) {
        void info("automatic cloud backup uploaded");
        // The server took this PC's backup, so no other install writes as it.
        this.setFor(generation, {
          autoBackupError: null,
          writerMoved: null,
          autoUploads: this.state.autoUploads + 1,
        });
      } else {
        this.setFor(generation, { autoBackupError: null });
      }
    } catch (error) {
      // A locked store waits for the player, which the Cloud page asks for.
      if (coreErrorKind(error) === "locked") return;
      // The next check tries again, the app works without the cloud.
      this.setFor(generation, { autoBackupError: describeError(error) });
      void warn(`automatic cloud backup failed: ${describeError(error)}`);
    }
  }

  readonly setAutoBackup = async (enabled: boolean) => {
    this.set({ autoBackup: enabled });
    try {
      await this.save(SETTINGS.cloudAutoBackup, enabled);
    } catch (error) {
      this.set({ autoBackup: !enabled });
      throw error;
    }
  };

  /** Takes the switch from the settings, after a restore replaced them. */
  readonly followAutoBackup = (enabled: boolean) => {
    if (enabled !== this.state.autoBackup) this.set({ autoBackup: enabled });
  };

  /**
   * On a phone, whether Vaultime may reach the server at `address`. `ask`
   * asks the player for the network at home where Android still lets it.
   * Once they refused, the page points to the app's settings until they
   * allow it there, as Android asks no more.
   */
  private async reachable(address: string | null | undefined, ask: boolean): Promise<boolean> {
    if (!PHONE || !address) return true;
    const allowed = await (ask ? allowServer(address) : mayReachServer(address));
    const refused = ask || this.state.homeNetwork === "refused";
    this.set({ homeNetwork: allowed ? null : refused ? "refused" : "ask" });
    return allowed;
  }

  /** Asks the player for the network at home, then checks the cloud again. */
  readonly allowHomeNetwork = async () => {
    if (await this.reachable(this.state.account?.server, true)) await this.checkCloud();
  };

  /** Checks the server at `address` and remembers it for this PC. */
  readonly connectServer = (address: string) => this.checkServer(address, true);

  private async checkServer(address: string, ask: boolean) {
    const check = ++this.serverChecks;
    if (!(await this.reachable(address, ask))) throw new Error(HOME_NETWORK_REFUSED);
    const found = await checkCloudServer(address).catch((error: unknown) => {
      const refused = refusedCertificate(error);
      if (check === this.serverChecks) this.set({ untrusted: refused ? { address, ...refused } : null });
      throw error;
    });
    if (check === this.serverChecks) {
      this.set({ server: found, untrusted: null });
      await this.save(SETTINGS.cloudServer, found.address);
      this.savedServer = found.address;
    }
    return found;
  };

  /** Trusts the certificate the last Connect showed, then connects again. */
  readonly trustServer = async () => {
    const untrusted = this.state.untrusted;
    if (!untrusted) return;
    await trustServerCertificate(untrusted.address, untrusted.fingerprint);
    await this.connectServer(untrusted.address);
  };

  /** Lets the player pick another server. */
  readonly forgetServer = () => {
    this.serverChecks += 1;
    this.set({ server: null });
  };

  /** Connects to the server of the last sign-in, once per run, so Change stays on the address field. */
  readonly reconnectServer = () => {
    const saved = this.savedServer;
    if (this.reconnected || !saved) return;
    this.reconnected = true;
    // Only Connect asks for the network at home, never opening the page.
    this.checkServer(saved, false).catch(logFailure("connecting to the server of the last sign-in"));
  };

  /** A new sign-in starts without what the one before left. */
  private async signedInAnew() {
    this.generation += 1;
    this.set({
      writerMoved: null,
      autoBackupError: null,
      autoMergeError: null,
      waitingMerges: [],
      signInEnded: false,
    });
    await this.readAccount();
  }

  /**
   * Shows a new recovery key until the player says they saved it. The key
   * sets a new password on its own, so the window is out of screenshots and
   * shared screens before its first frame and until it closes.
   */
  private async showRecoveryKey(key: string, replaced: boolean) {
    const exposed = await holdProtection("the key");
    // A key shown meanwhile holds the protection already.
    if (this.state.recoveryKey) void protectWindow(false).catch(() => {});
    this.set({ recoveryKey: { key, replaced, exposed } });
  }

  /** Shows the key of a new or moved account and signs in anew. */
  private async madeAccount(shown: ShownKey) {
    // Shown before anything else can fail, as the account exists from here.
    await this.showRecoveryKey(shown.key, false);
    await this.signedInAnew();
  }

  /**
   * Runs a step that may leave the sign-in with a step whose answer got
   * lost, which the page then offers to finish.
   */
  private async stepping<T>(step: () => Promise<T>): Promise<T> {
    try {
      return await step();
    } catch (error) {
      await this.readAccount().catch(logFailure("reading the cloud sign-in again"));
      throw error;
    }
  }

  /**
   * Sends the step whose answer got lost again when it shows nothing once
   * done, so it never holds backups up until the player picks Finish. One
   * that makes a recovery key waits for Finish, which shows it.
   */
  private async finishQuietly() {
    const server = this.state.pending?.server;
    if (!server || !(await this.reachable(server, false).catch(() => false))) return;
    const signedIn = this.state.account !== null;
    try {
      const finished = await cloudFinishQuietly();
      if (finished === "delete_account") this.signedOut();
      else if (finished && !signedIn) await this.signedInAnew();
      else if (finished) await this.readAccount();
    } catch (error) {
      // The next check or Finish sends it again, and a step the server refused is gone.
      if (coreErrorKind(error) === "locked") return;
      void warn(`finishing a cloud step in the background failed: ${describeError(error)}`);
      await this.readAccount().catch(logFailure("reading the cloud sign-in again"));
    }
  }

  /** Sends the step whose answer got lost again and shows the recovery key it made. */
  readonly finish = async () => {
    const pending = this.state.pending;
    const signedIn = this.state.account !== null;
    const shown = await this.stepping(() => (signedIn ? this.signedIn(cloudFinish) : cloudFinish()));
    if (shown) await this.showRecoveryKey(shown.key, pending?.step === "new_recovery_key");
    if (pending?.step === "delete_account") this.signedOut();
    else if (!signedIn) await this.signedInAnew();
    else await this.readAccount();
  };

  readonly dismissRecoveryKey = () => {
    if (!this.state.recoveryKey) return;
    this.set({ recoveryKey: null });
    void protectWindow(false).catch(() => {});
  };

  readonly signIn = async (server: string, username: string, password: string) => {
    await this.stepping(() => cloudSignIn(server, username, password));
    await this.signedInAnew();
  };

  /** Makes the account and shows its recovery key. `signupCode` only for a server that asks for one. */
  readonly signUp = async (server: string, username: string, password: string, signupCode: string | null) => {
    const shown = await this.stepping(() => cloudSignUp(server, username, password, signupCode)).catch(
      async (error: unknown) => {
        // A server that started asking for a code since its check gets the field shown now.
        if (coreErrorKind(error) !== "offline") {
          await this.connectServer(server).catch(logFailure("checking the server again"));
        }
        throw error;
      },
    );
    await this.madeAccount(shown);
  };

  /** Sets a new password with the recovery key and signs this PC in. */
  readonly recover = async (server: string, username: string, recoveryKey: string, newPassword: string) => {
    await this.stepping(() => cloudRecover(server, username, recoveryKey, newPassword));
    await this.signedInAnew();
  };

  /** Moves the account of 0.7 with a new password and shows its recovery key. */
  readonly moveOldAccount = async (oldPassword: string, newPassword: string, oldPassphrase: string | null) => {
    // A sign-in of 0.7 that no longer works is gone from the core.
    const shown = await this.stepping(() => cloudMoveOldAccount(oldPassword, newPassword, oldPassphrase));
    await this.madeAccount(shown);
  };

  readonly changePassword = async (current: string, next: string, signOutOthers: boolean) => {
    await this.stepping(() => this.signedIn(() => cloudChangePassword(current, next, signOutOthers)));
  };

  /** Replaces the recovery key with the current password and shows the new one. */
  readonly newRecoveryKey = async (password: string) => {
    const shown = await this.stepping(() => this.signedIn(() => cloudNewRecoveryKey(password)));
    await this.showRecoveryKey(shown.key, true);
  };

  readonly signOut = async () => {
    await cloudSignOut();
    this.signedOut();
  };

  /** Deletes the account and its backups on the server with the current password, which signs this PC out. */
  readonly deleteAccount = async (password: string) => {
    await this.stepping(() => this.signedIn(() => cloudDeleteAccount(password)));
    this.signedOut();
  };

  /** Forgets what the pages show of the account this PC left. */
  private signedOut() {
    this.generation += 1;
    this.set({
      account: null,
      oldAccount: null,
      pending: null,
      writerMoved: null,
      autoBackupError: null,
      autoMergeError: null,
      waitingMerges: [],
      homeNetwork: null,
      signInEnded: false,
    });
  }

  /** Tells the server this PC's name again, as after a rename. */
  readonly describeDevice = async () => this.signedIn(cloudDescribeDevice);

  /** On a PC, opens a link for a phone to join this account. */
  readonly openLink = async () => this.signedIn(cloudOpenLink);

  readonly linkStatus = async () => this.signedIn(cloudLinkStatus);

  readonly approveLink = async () => this.signedIn(cloudApproveLink);

  readonly closeLink = async () => cloudCloseLink();

  /**
   * On a phone, joins the account of the code it read once the player
   * allowed the network at home for a server there. Returns the digits.
   */
  readonly joinLink = async (server: string) => {
    if (!(await this.reachable(server, true))) throw new Error(HOME_NETWORK_REFUSED);
    return cloudJoinLink();
  };

  /** On a phone, asks for the sign-in its PC let it in with, and reads the account once it came. */
  readonly claimLink = async () => {
    const status = await cloudClaimLink();
    if (status === "joined") await this.signedInAnew();
    return status;
  };

  readonly listDevices = async () => this.signedIn(cloudDevices);

  readonly removeDevice = async (deviceId: string) => this.signedIn(() => cloudRemoveDevice(deviceId));

  readonly listBackups = async () => this.signedIn(cloudBackups);

  readonly getStorage = async () => this.signedIn(cloudStorage);

  readonly uploadRemoteBackup = async () => {
    const generation = this.generation;
    const result = await this.signedIn(cloudUpload);
    this.setFor(generation, { writerMoved: null });
    return result;
  };

  readonly restoreRemoteBackup = async (backupId: string, takeOver: boolean) =>
    this.signedIn(() => cloudRestore(backupId, takeOver));

  readonly deleteBackup = async (backupId: string) => this.signedIn(() => cloudDeleteBackup(backupId));

  readonly listCloudPcs = async () => this.signedIn(cloudPcs);

  readonly previewCloudMerge = async (backupId: string, trustNewKeys: boolean) =>
    this.signedIn(() => cloudPreviewMerge(backupId, trustNewKeys));

  readonly mergeCloudBackup = async (backupId: string, choices: GameChoice[], trustNewKeys: boolean) => {
    const generation = this.generation;
    const summary = await this.signedIn(() => cloudMerge(backupId, choices, trustNewKeys));
    this.setFor(generation, {
      waitingMerges: this.state.waitingMerges.filter((merge) => merge.device_id !== summary.device_id),
    });
    return summary;
  };

  readonly discardCloudMerge = async (backupId: string) => {
    await discardCloudMergeCommand(backupId);
  };

  /** Takes this PC's place back from another install that backs up as it, once the player says so. */
  readonly reclaimPc = async () => {
    const generation = this.generation;
    await this.signedIn(cloudReclaimPc);
    this.setFor(generation, { writerMoved: null });
  };
}
