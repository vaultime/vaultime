// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { CLOUD_AUTO_BACKUP_CHECK_MS } from "@/lib/constants";
import { CAN } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import { useSettings } from "@/features/settings/settings-context";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { CloudStore } from "./cloud-store";

/** The cloud session of this PC for the pages, kept by a `CloudStore`. */
export function CloudSessionProvider({ children }: { children: ReactNode }) {
  const { get, read: settingsRead, save, reloads } = useSettings();
  const [store] = useState(
    () => new CloudStore({ save, server: get(SETTINGS.cloudServer), autoBackup: get(SETTINGS.cloudAutoBackup) }),
  );
  const state = useSyncExternalStore(store.subscribe, store.getState);
  // Unset on PCs from before the switch, until the first start decides. A
  // build without cloud backup never looks for a saved session.
  const cloudBackup = CAN.cloudBackup ? get(SETTINGS.cloudBackup) : false;
  const enabled = cloudBackup === true;
  // Turned off, there is no saved session to look for.
  const initializing = cloudBackup !== false && state.bootstrapping;

  useEffect(() => {
    void store.start(cloudBackup, settingsRead);
  }, [store, cloudBackup, settingsRead]);

  // A restore replaces the setting, and the switch takes the restored one.
  const restoredAutoBackup = useEffectEvent(() => store.followAutoBackup(get(SETTINGS.cloudAutoBackup)));
  useEffect(() => {
    restoredAutoBackup();
  }, [reloads]);

  // Backs up and merges while this PC is signed in with its backups
  // unlocked, at once and then on every check. Turning automatic backups on
  // checks at once too.
  const accountId = state.session?.user.id ?? null;
  useEffect(() => {
    if (initializing || !accountId || !state.backupKeyReady) return;
    const first = window.setTimeout(() => void store.checkCloud(), 0);
    const timer = window.setInterval(() => void store.checkCloud(), CLOUD_AUTO_BACKUP_CHECK_MS);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [store, initializing, accountId, state.backupKeyReady, state.autoBackup]);

  const value = useMemo<CloudSessionContextValue>(
    () => ({
      enabled,
      server: state.server,
      connectServer: store.connectServer,
      forgetServer: store.forgetServer,
      reconnectServer: store.reconnectServer,
      initializing,
      session: state.session,
      device: state.device,
      deviceError: state.deviceError,
      connectionError: state.connectionError,
      backupKeyReady: state.backupKeyReady,
      autoBackup: state.autoBackup,
      autoBackupError: state.autoBackupError,
      setAutoBackup: store.setAutoBackup,
      login: store.login,
      signUp: store.signUp,
      setBackupPassphrase: store.setBackupPassphrase,
      forgetBackupPassphrase: store.forgetBackupPassphrase,
      changePassword: store.changePassword,
      logout: store.logout,
      refreshSession: store.refreshSession,
      registerCurrentDevice: store.registerCurrentDevice,
      listDevices: store.listDevices,
      removeDevice: store.removeDevice,
      listBackups: store.listBackups,
      getStorage: store.getStorage,
      uploadRemoteBackup: store.uploadRemoteBackup,
      restoreRemoteBackup: store.restoreRemoteBackup,
      deleteBackup: store.deleteBackup,
      listCloudPcs: store.listCloudPcs,
      previewCloudMerge: store.previewCloudMerge,
      mergeCloudBackup: store.mergeCloudBackup,
      discardCloudMerge: store.discardCloudMerge,
      waitingMerges: state.waitingMerges,
    }),
    [store, state, enabled, initializing],
  );

  return <CloudSessionContext.Provider value={value}>{children}</CloudSessionContext.Provider>;
}
