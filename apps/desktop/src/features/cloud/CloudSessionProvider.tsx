// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { usageReadsSettled } from "@/features/phone/usage-read";
import { AFTER_PLAY_EVENT, CLOUD_AUTO_BACKUP_CHECK_MS, CLOUD_SIGN_IN_READ_EVENT, PHONE_CLOUD_CHECK_MS } from "@/lib/constants";
import { CAN, listen, PHONE } from "@/lib/platform";
import { logFailure } from "@/lib/utils";
import { useOnShown, usePageVisible } from "@/lib/use-page-visible";
import { SETTINGS } from "@/lib/settings";
import { useSettings } from "@/features/settings/settings-context";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { CloudStore } from "./cloud-store";
import { RecoveryKeyDialog } from "./RecoveryKeyDialog";

/** The cloud of this PC for the pages, kept by a `CloudStore`. */
export function CloudSessionProvider({ children }: { children: ReactNode }) {
  const { get, read: settingsRead, save, reloads } = useSettings();
  const [store] = useState(
    () => new CloudStore({ save, server: get(SETTINGS.cloudServer), autoBackup: get(SETTINGS.cloudAutoBackup) }),
  );
  const state = useSyncExternalStore(store.subscribe, store.getState);
  // Unset on PCs from before the switch, until the first start decides. A
  // build without cloud backup never looks for a kept sign-in.
  const cloudBackup = CAN.cloudBackup ? get(SETTINGS.cloudBackup) : false;
  const enabled = cloudBackup === true;
  // Turned off, there is no sign-in to look for.
  const initializing = cloudBackup !== false && state.bootstrapping;

  useEffect(() => {
    void store.start(cloudBackup, settingsRead);
  }, [store, cloudBackup, settingsRead]);

  // The core reads the sign-in once the window comes in front, which a store
  // locked to reads that never ask waited for. A phone's store never asks.
  useEffect(() => {
    if (PHONE) return;
    const stop = listen(CLOUD_SIGN_IN_READ_EVENT, () => {
      store.signInRead().catch(logFailure("reading the cloud sign-in again"));
    });
    return () => {
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, [store]);

  // Backs up and merges while this PC is signed in, at once and then on
  // every check. Turning automatic backups on checks at once too. A phone
  // syncs through it while Vaultime is in front, at once each time it
  // comes back, as Android stops the page behind other apps, and every
  // PHONE_CLOUD_CHECK_MS, and backs up once something changed and its
  // newest backup is PHONE_CLOUD_BACKUP_INTERVAL_SECS old.
  const accountId = state.account?.account_id ?? null;
  const visible = usePageVisible();
  const awake = !PHONE || visible;
  useEffect(() => {
    if (initializing || !accountId || !awake) return;
    // A phone's read on coming back goes first, so the upload carries what it wrote.
    const check = () => void usageReadsSettled().then(() => store.checkCloud());
    const first = window.setTimeout(check, 0);
    const timer = window.setInterval(check, PHONE ? PHONE_CLOUD_CHECK_MS : CLOUD_AUTO_BACKUP_CHECK_MS);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [store, initializing, accountId, state.autoBackup, awake]);
  // A desktop waits in the tray for hours between its checks, so showing the
  // window checks at once. A phone checks each time it comes back above.
  useOnShown(() => {
    if (!PHONE && !initializing && accountId) void store.checkCloud();
  });

  // The core says when a PC's play settled after a game, or when its upload
  // may go, and the check uploads it once the newest backup is an hour old.
  const afterPlay = useEffectEvent(() => {
    if (!initializing && accountId) void store.checkCloud();
  });
  useEffect(() => {
    if (PHONE) return;
    const stop = listen(AFTER_PLAY_EVENT, () => afterPlay());
    return () => {
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);

  // A restore replaces the setting, and the switch takes the restored one.
  // It also brings back an older history, so the newer play of the other
  // devices comes in at once.
  const restored = useEffectEvent(() => {
    store.followAutoBackup(get(SETTINGS.cloudAutoBackup));
    if (reloads > 0 && !initializing && accountId) void store.checkCloud();
  });
  useEffect(() => {
    restored();
  }, [reloads]);

  const value = useMemo<CloudSessionContextValue>(
    () => ({
      enabled,
      server: state.server,
      connectServer: store.connectServer,
      forgetServer: store.forgetServer,
      reconnectServer: store.reconnectServer,
      untrusted: state.untrusted,
      trustServer: store.trustServer,
      initializing,
      locked: state.locked,
      unlock: store.unlock,
      account: state.account,
      oldAccount: state.oldAccount,
      pending: state.pending,
      finish: store.finish,
      writerMoved: state.writerMoved,
      autoBackup: state.autoBackup,
      autoBackupError: state.autoBackupError,
      autoMergeError: state.autoMergeError,
      autoUploads: state.autoUploads,
      signInEnded: state.signInEnded,
      setAutoBackup: store.setAutoBackup,
      signIn: store.signIn,
      signUp: store.signUp,
      recover: store.recover,
      moveOldAccount: store.moveOldAccount,
      changePassword: store.changePassword,
      newRecoveryKey: store.newRecoveryKey,
      recoveryKey: state.recoveryKey,
      dismissRecoveryKey: store.dismissRecoveryKey,
      signOut: store.signOut,
      deleteAccount: store.deleteAccount,
      describeDevice: store.describeDevice,
      openLink: store.openLink,
      linkStatus: store.linkStatus,
      approveLink: store.approveLink,
      closeLink: store.closeLink,
      joinLink: store.joinLink,
      claimLink: store.claimLink,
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
      reclaimPc: store.reclaimPc,
      homeNetwork: state.homeNetwork,
      allowHomeNetwork: store.allowHomeNetwork,
    }),
    [store, state, enabled, initializing],
  );

  // Over every page, so a new recovery key stays in view wherever the player goes.
  return (
    <CloudSessionContext.Provider value={value}>
      {children}
      <RecoveryKeyDialog />
    </CloudSessionContext.Provider>
  );
}
