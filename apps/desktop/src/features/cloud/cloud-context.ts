// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { createContext, useContext } from "react";
import type {
  AutoMerge,
  ClaimStatus,
  CloudAccount,
  CloudBackupRecord,
  CloudBackupRestoreResult,
  CloudBackupUploadResult,
  CloudDevice,
  CloudPc,
  CloudServerInfo,
  CloudStorage,
  GameChoice,
  LinkStatus,
  MergePreview,
  MergeSummary,
  OldAccount,
  OpenedLink,
  PendingStep,
} from "@/lib/types";
import type { HomeNetwork, ShownRecoveryKey, UntrustedServer } from "./cloud-store";

export interface CloudSessionContextValue {
  /** Whether this PC uses cloud backup, which brings the Cloud page. Off on new installs. */
  enabled: boolean;
  /** The server to sign in to, checked, while this PC is signed out. */
  server: CloudServerInfo | null;
  /** Checks the server at `address` and remembers it for this PC. */
  connectServer: (address: string) => Promise<CloudServerInfo>;
  /** Lets the player pick another server. */
  forgetServer: () => void;
  /** The server of the last Connect, when it showed a certificate of its own. */
  untrusted: UntrustedServer | null;
  /** Trusts the certificate the last Connect showed, then connects again. */
  trustServer: () => Promise<void>;
  /** Connects to the server of the last sign-in, once per run. A failure only goes to the log. */
  reconnectServer: () => void;
  initializing: boolean;
  /** Whether the credential store keeps the sign-in locked to reads that never ask, until the player unlocks it. */
  locked: boolean;
  /** Reads the sign-in as the player asked, which lets a locked credential store ask to be unlocked. */
  unlock: () => Promise<void>;
  /** The account this PC is signed in to. The core keeps the sign-in and the keys. */
  account: CloudAccount | null;
  /** An account of 0.7 this PC is still signed in to, which moves with a new password. */
  oldAccount: OldAccount | null;
  /** A step of the sign-in whose answer got lost, until it is done or left. */
  pending: PendingStep | null;
  /** Sends the step whose answer got lost again, and shows the recovery key it made. */
  finish: () => Promise<void>;
  /** Why the server refused this PC's backup as another install backs up as it, until one works. */
  writerMoved: string | null;
  /** Whether a signed in device uploads its backups by itself. */
  autoBackup: boolean;
  /** Why the last automatic backup failed, until one succeeds. */
  autoBackupError: string | null;
  /** Why the last automatic merge from the cloud failed, until one succeeds. */
  autoMergeError: string | null;
  /** Counts the automatic backups this run uploaded, so a list of backups on screen reads again. */
  autoUploads: number;
  /** Whether the sign-in ended while this PC used it, until it signs in again. */
  signInEnded: boolean;
  setAutoBackup: (enabled: boolean) => Promise<void>;
  signIn: (server: string, username: string, password: string) => Promise<void>;
  /** Makes the account and shows its recovery key. `signupCode` only for a server that asks for one. */
  signUp: (server: string, username: string, password: string, signupCode: string | null) => Promise<void>;
  /** Sets a new password with the recovery key and signs this PC in. */
  recover: (server: string, username: string, recoveryKey: string, newPassword: string) => Promise<void>;
  /** Moves the account of 0.7 with a new password and shows its recovery key. */
  moveOldAccount: (oldPassword: string, newPassword: string, oldPassphrase: string | null) => Promise<void>;
  changePassword: (current: string, next: string, signOutOthers: boolean) => Promise<void>;
  /** Replaces the recovery key with the current password and shows the new one. */
  newRecoveryKey: (password: string) => Promise<void>;
  /** A new recovery key, shown until the player says they saved it. */
  recoveryKey: ShownRecoveryKey | null;
  dismissRecoveryKey: () => void;
  signOut: () => Promise<void>;
  /** Deletes the account and its backups on the server with the current password, which signs this PC out. */
  deleteAccount: (password: string) => Promise<void>;
  /** Tells the server this PC's name again, as after a rename. */
  describeDevice: () => Promise<void>;
  /** On a PC, opens a link for a phone to join this account, with the QR code that shows it. */
  openLink: () => Promise<OpenedLink>;
  linkStatus: () => Promise<LinkStatus>;
  /** Lets in the phone that asks, once the player saw the same digits on both. */
  approveLink: () => Promise<void>;
  closeLink: () => Promise<void>;
  /** On a phone, joins the account of the code read last. Returns the digits its PC shows too. */
  joinLink: (server: string) => Promise<string>;
  /** On a phone, asks for the sign-in its PC let it in with. */
  claimLink: () => Promise<ClaimStatus>;
  /** Every device signed in to the account. */
  listDevices: () => Promise<CloudDevice[]>;
  removeDevice: (deviceId: string) => Promise<void>;
  listBackups: () => Promise<CloudBackupRecord[]>;
  getStorage: () => Promise<CloudStorage>;
  uploadRemoteBackup: () => Promise<CloudBackupUploadResult>;
  /** With `takeOver`, a fresh install continues as the PC that made the backup. */
  restoreRemoteBackup: (backupId: string, takeOver: boolean) => Promise<CloudBackupRestoreResult>;
  deleteBackup: (backupId: string) => Promise<void>;
  /** The newest cloud backup of every other PC of the account. */
  listCloudPcs: () => Promise<CloudPc[]>;
  previewCloudMerge: (backupId: string, trustNewKeys: boolean) => Promise<MergePreview>;
  mergeCloudBackup: (backupId: string, choices: GameChoice[], trustNewKeys: boolean) => Promise<MergeSummary>;
  discardCloudMerge: (backupId: string) => Promise<void>;
  /** Newer backups of PCs merged before that did not come in by themselves, as they need the player. */
  waitingMerges: AutoMerge[];
  /** Takes this PC's place back from another install that backs up as it. */
  reclaimPc: () => Promise<void>;
  /** On a phone, why its server at home is out of reach, until it is in reach. */
  homeNetwork: HomeNetwork | null;
  /** Asks the player for the network at home, then checks the cloud again. */
  allowHomeNetwork: () => Promise<void>;
}

export const CloudSessionContext = createContext<CloudSessionContextValue | null>(null);

export function useCloudSession(): CloudSessionContextValue {
  const value = useContext(CloudSessionContext);
  if (!value) {
    throw new Error("useCloudSession must be used within CloudSessionProvider");
  }
  return value;
}
