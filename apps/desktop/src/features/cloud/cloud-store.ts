// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The cloud session of this PC outside React: what the pages show of it, and
// every call that signs in or reaches the server. The calls are bound once,
// so pages and effects can depend on them.

import {
  BACKUP_PASSPHRASE_TOO_SHORT,
  CloudApiError,
  cloudDelete,
  cloudGetJson,
  cloudPostJson,
} from "@/lib/cloud-api";
import {
  CLOUD_AUTO_BACKUP_INTERVAL_MS,
  MIN_BACKUP_PASSPHRASE_CHARS,
  TOKEN_REFRESH_MARGIN_MS,
} from "@/lib/constants";
import { info, warn } from "@/lib/platform";
import { SETTINGS, type SaveSetting } from "@/lib/settings";
import {
  checkCloudServer,
  clearCloudBackupKeySecure,
  discardCloudMerge as discardCloudMergeCommand,
  getAppVersion,
  getPlatform,
  getBackupDeviceId,
  hasCloudBackupKeySecure,
  isDevelopmentBuild,
  listCloudPcs as listCloudPcsCommand,
  mergeCloudBackup as mergeCloudBackupCommand,
  mergeDueCloudBackups,
  openPcNames,
  previewCloudMerge as previewCloudMergeCommand,
  restoreRemoteBackup as restoreRemoteBackupCommand,
  sealPcName,
  uploadRemoteBackup as uploadRemoteBackupCommand,
} from "@/lib/tauri";
import type {
  AutoMerge,
  CloudAuthSession,
  CloudBackupRecord,
  CloudDevice,
  CloudServerInfo,
  CloudStorage,
  GameChoice,
} from "@/lib/types";
import { createTokenRefresher } from "@/lib/token-refresh";
import { describeError, logFailure } from "@/lib/utils";
import { signUpRequest } from "./credentials";
import {
  backupsForKeyCheck,
  clearPersistedSessionStorage,
  ensureBackupKeyForSession,
  forgetStoredSession,
  getDeviceName,
  getOrCreateClientDeviceId,
  isExpired,
  loadPersistedSession,
  persistBackupPassphrase,
  persistCloudSession,
  revokeLateSession,
  shouldClearPersistedSession,
} from "./session-store";

/** A session the server hands out, which remembers that server. */
async function sessionFrom(server: string, path: string, body: unknown, accessToken?: string): Promise<CloudAuthSession> {
  const answer = await cloudPostJson<Omit<CloudAuthSession, "server">>(server, path, body, accessToken);
  return { ...answer, server };
}

/** Devices by the names their PCs sealed, where the backup key on this PC opens them. */
async function withOpenedNames(session: CloudAuthSession, devices: CloudDevice[]): Promise<CloudDevice[]> {
  const names = await openPcNames(
    session.user.id,
    devices.map((each) => each.sealed_name ?? null),
  ).catch((): (string | null)[] => []);
  return devices.map((each, index) => ({ ...each, device_name: names[index] ?? each.device_name }));
}

/** What the pages show of the cloud. */
export interface CloudState {
  /** Until the saved session was read and renewed at start. */
  bootstrapping: boolean;
  session: CloudAuthSession | null;
  /** The server to sign in to, checked, while this PC is signed out. */
  server: CloudServerInfo | null;
  device: CloudDevice | null;
  deviceError: string | null;
  /** Why the saved session could not be renewed at start, until the next renewal works. */
  connectionError: string | null;
  backupKeyReady: boolean;
  /** Whether a signed in PC uploads a backup once a day, as the switch shows it. */
  autoBackup: boolean;
  /** Why the last automatic backup failed, until one succeeds. */
  autoBackupError: string | null;
  /** Newer backups of PCs merged before that did not come in by themselves, as they need the player. */
  waitingMerges: AutoMerge[];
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
  /** The session the calls use, which a renewal swaps before the pages see it. */
  private current: CloudAuthSession | null = null;
  // Counts sign-outs, so a refresh that finishes after one cannot sign back in.
  private signOuts = 0;
  // Counts server checks, so one that finishes after a newer one or a change
  // of server is dropped.
  private serverChecks = 0;
  private reconnected = false;
  private started = false;
  // Set when the server could not be reached at start, so this PC registers
  // once a later renewal of the session works.
  private registerOnRenewal = false;
  private appVersion: string | null = null;
  private platform: string | null = null;
  private readonly refreshWithToken = createTokenRefresher<CloudAuthSession>(
    (stale) => sessionFrom(stale.server, "/v1/auth/refresh", { refresh_token: stale.refresh_token }),
    () => this.current,
    (next) => {
      this.current = next;
    },
  );

  constructor(settings: CloudSettings) {
    this.save = settings.save;
    this.savedServer = settings.server;
    this.state = {
      bootstrapping: true,
      session: null,
      server: null,
      device: null,
      deviceError: null,
      connectionError: null,
      backupKeyReady: false,
      autoBackup: settings.autoBackup,
      autoBackupError: null,
      waitingMerges: [],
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

  /**
   * Reads the saved session once and renews it. `decided` is the cloud
   * backup setting, null on PCs from before the switch until this decides.
   * Turned off, this PC never reads a saved session or reaches the server.
   */
  readonly start = async (decided: boolean | null, settingsRead: boolean) => {
    if (decided === false || this.started) return;
    this.started = true;

    const signOuts = this.signOuts;
    const { session: stored, keyringRead } = await loadPersistedSession();
    // A PC that never decided keeps cloud backup only while it is signed
    // in, and a sign-in to the hosted server no longer counts. Turning it
    // off takes a keyring and settings that could be read, so a locked
    // keyring at login or a failed read decides nothing for good. A
    // development build reads a sign-in of its own, so it decides nothing.
    if (
      decided === null &&
      (stored !== null || (keyringRead && settingsRead)) &&
      !(await isDevelopmentBuild().catch(() => true))
    ) {
      await this.save(SETTINGS.cloudBackup, stored !== null).catch(
        logFailure("deciding whether this PC uses cloud backup"),
      );
    }
    // Signed out while the keyring was read: the session read is gone.
    if (!stored || signOuts !== this.signOuts) {
      this.set({ bootstrapping: false });
      return;
    }

    this.applySession(stored);
    await this.syncBackupKeyState(stored);

    if (isExpired(stored.refresh_expires_at, 0)) {
      this.applyClearedSession();
      void forgetStoredSession();
      this.set({ bootstrapping: false });
      return;
    }

    try {
      const refreshed = await this.refreshWithToken(stored);
      if (signOuts !== this.signOuts) {
        revokeLateSession(refreshed);
        return;
      }
      this.applySession(refreshed);
      await persistCloudSession(refreshed);
      await this.syncBackupKeyState(refreshed);
      void this.tryRegisterDeviceForSession(refreshed);
    } catch (error) {
      if (shouldClearPersistedSession(error)) {
        this.applyClearedSession();
        void forgetStoredSession();
      } else {
        this.set({ connectionError: describeError(error) });
        this.registerOnRenewal = true;
      }
    } finally {
      this.set({ bootstrapping: false });
    }
  };

  /**
   * Uploads a backup when this PC's newest one on the server is a day old,
   * whatever the account's other PCs upload. Then the newer backups of PCs
   * merged here before come in.
   */
  readonly checkCloud = async () => {
    if (this.state.autoBackup) {
      try {
        const thisPc = await getBackupDeviceId();
        const backups = await this.listBackups();
        const newest = backups
          .filter((backup) => backup.status === "complete" && backup.metadata_json?.source_device_id === thisPc)
          .reduce((latest, backup) => Math.max(latest, Date.parse(backup.uploaded_at)), 0);
        if (Date.now() - newest >= CLOUD_AUTO_BACKUP_INTERVAL_MS) {
          await this.uploadRemoteBackup("Automatic");
          void info("automatic cloud backup uploaded");
        }
        this.set({ autoBackupError: null });
      } catch (error) {
        // The next check tries again, the app works without the cloud.
        this.set({ autoBackupError: describeError(error) });
        void warn(`automatic cloud backup failed: ${describeError(error)}`);
      }
    }
    try {
      const done = await this.withAuthenticatedSession((current) =>
        mergeDueCloudBackups(current.server, current.access_token, current.user.id),
      );
      this.set({ waitingMerges: done.filter((merge) => merge.outcome !== "merged") });
    } catch (error) {
      void warn(`automatic merge from the cloud failed: ${describeError(error)}`);
    }
  };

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

  private applySession(next: CloudAuthSession) {
    this.current = next;
    this.set({ session: next, connectionError: null });
    if (this.registerOnRenewal) {
      this.registerOnRenewal = false;
      void this.tryRegisterDeviceForSession(next);
    }
  }

  private applyClearedSession() {
    this.current = null;
    // The next sign-in registers this PC by itself.
    this.registerOnRenewal = false;
    this.set({ session: null, device: null, deviceError: null, connectionError: null, backupKeyReady: false });
  }

  /** Checks the server at `address` and remembers it for this PC. */
  readonly connectServer = async (address: string) => {
    const check = ++this.serverChecks;
    const found = await checkCloudServer(address);
    if (check === this.serverChecks) {
      this.set({ server: found });
      await this.save(SETTINGS.cloudServer, found.address);
      this.savedServer = found.address;
    }
    return found;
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
    this.connectServer(saved).catch(logFailure("connecting to the server of the last sign-in"));
  };

  readonly login = async (server: string, email: string, password: string, backupPassphrase?: string | null) => {
    const next = await sessionFrom(server, "/v1/auth/login", { email, password });
    await persistCloudSession(next);
    if (backupPassphrase?.trim()) {
      const backups = await backupsForKeyCheck(() =>
        cloudGetJson<CloudBackupRecord[]>(next.server, "/v1/backups", next.access_token),
      );
      await persistBackupPassphrase(next, backupPassphrase, backups);
      this.set({ backupKeyReady: true });
    } else {
      await this.syncBackupKeyState(next);
    }
    this.applySession(next);
    void this.tryRegisterDeviceForSession(next);
    return next;
  };

  readonly signUp = async (
    server: string,
    email: string,
    password: string,
    backupPassphrase: string,
    signupCode?: string | null,
  ) => {
    const next = await sessionFrom(server, "/v1/auth/signup", signUpRequest(email, password, signupCode)).catch(
      async (error: unknown) => {
        // A server that started asking for a code since its check gets the field shown now.
        if (error instanceof CloudApiError && error.status === 403) {
          await this.connectServer(server).catch(logFailure("checking the server again"));
        }
        throw error;
      },
    );
    await persistCloudSession(next);
    await persistBackupPassphrase(next, backupPassphrase, []);
    this.set({ backupKeyReady: true });
    this.applySession(next);
    void this.tryRegisterDeviceForSession(next);
    return next;
  };

  readonly setBackupPassphrase = async (passphrase: string) => {
    const current = this.current;
    if (!current) {
      throw new Error("Sign in before configuring a backup passphrase.");
    }

    const normalized = passphrase.trim();
    if (normalized.length < MIN_BACKUP_PASSPHRASE_CHARS) {
      throw new Error(BACKUP_PASSPHRASE_TOO_SHORT);
    }

    const signOuts = this.signOuts;
    const backups = await backupsForKeyCheck(() =>
      this.withAuthenticatedSession((active) =>
        cloudGetJson<CloudBackupRecord[]>(active.server, "/v1/backups", active.access_token),
      ),
    );
    await persistBackupPassphrase(current, normalized, backups);
    // Signed out while the check ran: the key must not stay behind.
    if (signOuts !== this.signOuts) {
      await clearCloudBackupKeySecure(current.user.id);
      throw new Error("You signed out of cloud backup.");
    }
    this.set({ backupKeyReady: true });
    // With the key this PC can seal its name for the server.
    const active = this.current;
    if (active) void this.tryRegisterDeviceForSession(active);
  };

  /** Removes the backup key from this PC, so a different passphrase can be set. */
  readonly forgetBackupPassphrase = async () => {
    const current = this.current;
    if (!current) {
      return;
    }
    await clearCloudBackupKeySecure(current.user.id);
    this.set({ backupKeyReady: false });
  };

  /** The server signs out every other device and returns a new session for this one. */
  readonly changePassword = async (currentPassword: string, newPassword: string) => {
    const next = await this.withAuthenticatedSession((current) =>
      sessionFrom(
        current.server,
        "/v1/auth/password",
        { current_password: currentPassword, new_password: newPassword },
        current.access_token,
      ),
    );
    await persistCloudSession(next);
    this.applySession(next);
  };

  readonly logout = async () => {
    this.signOuts += 1;
    const current = this.current;
    this.applyClearedSession();
    await clearPersistedSessionStorage(current?.user.id);

    if (!current) {
      return;
    }

    try {
      await cloudPostJson(current.server, "/v1/auth/logout", {
        refresh_token: current.refresh_token,
      });
    } catch {
      // Local logout should still succeed if the server-side refresh token is already gone.
    }
  };

  readonly refreshSession = async () => {
    const current = this.current;
    if (!current) {
      return null;
    }

    if (isExpired(current.refresh_expires_at, 0)) {
      this.applyClearedSession();
      await forgetStoredSession();
      return null;
    }

    const signOuts = this.signOuts;
    try {
      const refreshed = await this.refreshWithToken(current);
      if (signOuts !== this.signOuts) {
        revokeLateSession(refreshed);
        return null;
      }
      this.applySession(refreshed);
      await persistCloudSession(refreshed);
      await this.syncBackupKeyState(refreshed);
      return refreshed;
    } catch (error) {
      if (shouldClearPersistedSession(error)) {
        this.applyClearedSession();
        await forgetStoredSession();
        return null;
      }
      throw error;
    }
  };

  readonly registerCurrentDevice = async () => {
    const current = await this.ensureAuthenticatedSession();
    return this.registerDeviceForSession(current);
  };

  readonly listBackups = async () =>
    this.withAuthenticatedSession((current) =>
      cloudGetJson<CloudBackupRecord[]>(current.server, "/v1/backups", current.access_token),
    );

  readonly listDevices = async () =>
    this.withAuthenticatedSession(async (current) =>
      withOpenedNames(current, await cloudGetJson<CloudDevice[]>(current.server, "/v1/devices", current.access_token)),
    );

  readonly removeDevice = async (deviceId: string) => {
    await this.withAuthenticatedSession((current) =>
      cloudDelete(current.server, `/v1/devices/${encodeURIComponent(deviceId)}`, current.access_token),
    );
  };

  readonly getStorage = async () =>
    this.withAuthenticatedSession((current) =>
      cloudGetJson<CloudStorage>(current.server, "/v1/storage", current.access_token),
    );

  readonly uploadRemoteBackup = async (label?: string | null) =>
    this.withAuthenticatedSession(async (current) => {
      await ensureBackupKeyForSession(current);
      const activeDeviceId = await this.ensureRemoteBackupDeviceId();
      return uploadRemoteBackupCommand(current.server, current.access_token, current.user.id, activeDeviceId, label ?? null);
    });

  readonly restoreRemoteBackup = async (backupId: string, takeOver: boolean) =>
    this.withAuthenticatedSession(async (current) => {
      await ensureBackupKeyForSession(current);
      return restoreRemoteBackupCommand(current.server, current.access_token, current.user.id, backupId, takeOver);
    });

  readonly listCloudPcs = async () =>
    this.withAuthenticatedSession(async (current) => {
      await ensureBackupKeyForSession(current);
      return listCloudPcsCommand(current.server, current.access_token, current.user.id);
    });

  readonly previewCloudMerge = async (backupId: string, trustNewKeys: boolean) =>
    this.withAuthenticatedSession(async (current) => {
      await ensureBackupKeyForSession(current);
      return previewCloudMergeCommand(current.server, current.access_token, current.user.id, backupId, trustNewKeys);
    });

  readonly mergeCloudBackup = async (backupId: string, choices: GameChoice[], trustNewKeys: boolean) => {
    const summary = await this.withAuthenticatedSession(async (current) => {
      await ensureBackupKeyForSession(current);
      return mergeCloudBackupCommand(current.server, current.access_token, current.user.id, backupId, choices, trustNewKeys);
    });
    this.set({ waitingMerges: this.state.waitingMerges.filter((merge) => merge.device_id !== summary.device_id) });
    return summary;
  };

  readonly discardCloudMerge = async (backupId: string) => {
    await discardCloudMergeCommand(backupId);
  };

  readonly deleteBackup = async (backupId: string) =>
    this.withAuthenticatedSession((current) =>
      cloudDelete(current.server, `/v1/backups/${encodeURIComponent(backupId)}`, current.access_token),
    );

  private async ensureAuthenticatedSession() {
    const current = this.current;
    if (!current) {
      throw new Error("Sign in to use cloud backup.");
    }

    if (isExpired(current.refresh_expires_at, 0)) {
      this.applyClearedSession();
      void forgetStoredSession();
      throw new Error("Your cloud session expired. Sign in again.");
    }

    if (isExpired(current.expires_at, TOKEN_REFRESH_MARGIN_MS)) {
      return this.refreshForAction(current);
    }

    return current;
  }

  /**
   * Refreshes the session for an action. A refresh that finishes after
   * signing out is revoked, and one the server refuses ends the session.
   */
  private async refreshForAction(current: CloudAuthSession): Promise<CloudAuthSession> {
    const signOuts = this.signOuts;
    let refreshed: CloudAuthSession;
    try {
      refreshed = await this.refreshWithToken(current);
    } catch (error) {
      if (shouldClearPersistedSession(error)) {
        this.applyClearedSession();
        void forgetStoredSession();
        throw new Error("Your cloud session expired. Sign in again.", {
          cause: error,
        });
      }
      throw error;
    }
    if (signOuts !== this.signOuts) {
      revokeLateSession(refreshed);
      throw new Error("You signed out of cloud backup.");
    }
    this.applySession(refreshed);
    await persistCloudSession(refreshed);
    return refreshed;
  }

  private async withAuthenticatedSession<T>(action: (activeSession: CloudAuthSession) => Promise<T>): Promise<T> {
    let current = await this.ensureAuthenticatedSession();

    try {
      return await action(current);
    } catch (error) {
      if (error instanceof CloudApiError && error.status === 401) {
        current = await this.refreshForAction(current);
        await this.syncBackupKeyState(current);
        return action(current);
      }

      throw error;
    }
  }

  private async registerDeviceForSession(activeSession: CloudAuthSession) {
    // An answer that comes after signing out shows nothing.
    const signOuts = this.signOuts;
    try {
      const appVersion = await this.cachedAppVersion();
      const platform = await this.cachedPlatform();
      const payload = {
        client_device_id: getOrCreateClientDeviceId(),
        device_name: getDeviceName(platform),
        platform,
        app_version: appVersion,
        // The name the player gave this PC, which only their own PCs can open.
        sealed_name: await sealPcName(activeSession.user.id).catch(() => null),
      };

      const registered = await cloudPostJson<CloudDevice>(
        activeSession.server,
        "/v1/devices/register",
        payload,
        activeSession.access_token,
      );

      const [named] = await withOpenedNames(activeSession, [registered]);
      if (signOuts === this.signOuts) this.set({ device: named, deviceError: null });
      return named;
    } catch (error) {
      if (signOuts === this.signOuts) this.set({ deviceError: describeError(error) });
      throw error;
    }
  }

  private async tryRegisterDeviceForSession(activeSession: CloudAuthSession) {
    try {
      return await this.registerDeviceForSession(activeSession);
    } catch {
      return null;
    }
  }

  private async ensureRemoteBackupDeviceId() {
    const known = this.state.device?.client_device_id;
    if (known) {
      return known;
    }

    try {
      const registered = await this.registerCurrentDevice();
      return registered?.client_device_id ?? null;
    } catch {
      return null;
    }
  }

  private async cachedAppVersion() {
    if (this.appVersion) {
      return this.appVersion;
    }

    // A failure is not kept, so the next registration asks again.
    try {
      this.appVersion = await getAppVersion();
      return this.appVersion;
    } catch {
      return "unknown";
    }
  }

  private async cachedPlatform() {
    if (this.platform) {
      return this.platform;
    }

    try {
      this.platform = await getPlatform();
      return this.platform;
    } catch {
      return "unknown";
    }
  }

  private async syncBackupKeyState(activeSession: CloudAuthSession) {
    const signOuts = this.signOuts;
    let ready = false;
    try {
      ready = await hasCloudBackupKeySecure(activeSession.user.id);
    } catch {
      // A keyring that cannot be read holds no key for this PC.
    }
    if (signOuts === this.signOuts) this.set({ backupKeyReady: ready });
    return ready;
  }
}
