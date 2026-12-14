// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useRef, useState } from "react";
import { HardDriveUpload, KeyRound, Loader2, LogOut, RefreshCw, ShieldCheck, Trash2 } from "lucide-react";
import { Notice, PageHeader, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { MoveAccountForm, RecoverForm, SignInForm, SignUpForm } from "@/features/cloud/AccountForms";
import { ChangePasswordDialog } from "@/features/cloud/ChangePasswordDialog";
import { DeleteAccountDialog } from "@/features/cloud/DeleteAccountDialog";
import { NewRecoveryKeyDialog } from "@/features/cloud/NewRecoveryKeyDialog";
import { ServerForm } from "@/features/cloud/ServerForm";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useLibrary } from "@/features/library/library-context";
import { useFinishRestore } from "@/features/settings/use-finish-restore";
import {
  CLOUD_AFTER_PLAY_INTERVAL_MS,
  HOUR_MS,
  MINUTE_MS,
  PHONE_CLOUD_BACKUP_INTERVAL_MS,
  SECOND_MS,
} from "@/lib/constants";
import { ANY_DEVICE, DEVICE, PHONE } from "@/lib/platform";
import type { CloudBackupRecord, CloudStorage, PendingStep } from "@/lib/types";
import { getThisPc } from "@/lib/tauri";
import { formatHoursShort } from "@/lib/time";
import { coreErrorKind, describeError } from "@/lib/utils";
import { plural } from "@/lib/words";
import { BackupRow, DeleteBackupDialog, RestoreBackupDialog } from "./BackupDialogs";
import { HomeNetworkNotice } from "./HomeNetworkNotice";
import { JoinByCodeSection } from "./JoinByCode";
import {
  backupSource,
  formatServerAddress,
  formatByteSize,
  loadCachedBackups,
  persistCachedBackups,
} from "./backups";
import { RegisteredPcsSection } from "./RegisteredPcsSection";

/** How often a PC uploads at most after play, "hour" or "2 hours". */
const AFTER_PLAY_EVERY =
  CLOUD_AFTER_PLAY_INTERVAL_MS === HOUR_MS ? "hour" : `${CLOUD_AFTER_PLAY_INTERVAL_MS / HOUR_MS} hours`;

export function CloudPage() {
  const {
    account,
    autoBackup,
    autoBackupError,
    autoMergeError,
    autoUploads,
    deleteBackup,
    getStorage,
    homeNetwork,
    initializing,
    listBackups,
    finish,
    locked,
    oldAccount,
    pending,
    reclaimPc,
    restoreRemoteBackup,
    server,
    setAutoBackup,
    signInEnded,
    signOut,
    unlock,
    uploadRemoteBackup,
    writerMoved,
  } = useCloudSession();
  const { thisDeviceId: deviceId } = useLibrary();
  const finishRestore = useFinishRestore();
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [authBusy, setAuthBusy] = useState(false);
  const [backupsLoading, setBackupsLoading] = useState(false);
  const [storage, setStorage] = useState<CloudStorage | null>(null);
  const [remoteBackupBusy, setRemoteBackupBusy] = useState(false);
  const [passwordDialogOpen, setPasswordDialogOpen] = useState(false);
  const [recoveryDialogOpen, setRecoveryDialogOpen] = useState(false);
  const [deleteAccountOpen, setDeleteAccountOpen] = useState(false);
  const [restoreDialogOpen, setRestoreDialogOpen] = useState(false);
  const [remoteBackups, setRemoteBackups] = useState<CloudBackupRecord[]>([]);
  // Whether the server listed the backups, now or last time, so a list that
  // failed never reads as a server without any.
  const [listed, setListed] = useState(false);
  const [restoreTarget, setRestoreTarget] = useState<CloudBackupRecord | null>(null);
  // Shown in the restore dialog, which covers the page while it is open.
  const [restoreError, setRestoreError] = useState<string | null>(null);
  // A restore that fails after the player closed its dialog says so on the page.
  const restoreShown = useRef(false);
  const [deleteTarget, setDeleteTarget] = useState<CloudBackupRecord | null>(null);
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [recovering, setRecovering] = useState(false);
  // A PC without history of its own continues as the PC of the backup it
  // restores. Null while the restore dialog still asks the core.
  const [freshInstall, setFreshInstall] = useState<boolean | null>(false);
  const [takeOver, setTakeOver] = useState(true);
  // The core takes over only what the dialog offered, so a check that failed
  // or a backup without its PC never takes over unasked.
  const takesOver =
    freshInstall === true &&
    deviceId !== null &&
    restoreTarget !== null &&
    backupSource(restoreTarget) !== null &&
    backupSource(restoreTarget) !== deviceId;
  const shownAccount = useRef<string | null>(null);
  const listRequests = useRef(0);

  function requestBackups(accountId: string) {
    const request = ++listRequests.current;
    // An answer for an account no longer shown, or older than the newest list asked for, is dropped.
    const current = () => request === listRequests.current && shownAccount.current === accountId;
    getStorage()
      .then((found) => {
        if (current()) setStorage(found);
      })
      .catch(() => {
        if (current()) setStorage(null);
      });
    return listBackups()
      .then((backups) => {
        if (!current()) return;
        setRemoteBackups(backups);
        setListed(true);
        persistCachedBackups(accountId, backups);
      })
      .catch((error: unknown) => {
        if (!current()) return;
        // A sign-in that ran out or a refusal says so instead.
        const cached = coreErrorKind(error) === "offline" ? loadCachedBackups(accountId) : null;
        if (cached) {
          setRemoteBackups(cached);
          setListed(true);
          setStatusMessage(
            "The cloud server is not reachable. Showing the cloud backups it listed last time.",
          );
        } else {
          setErrorMessage(describeError(error));
        }
      })
      .finally(() => {
        if (current()) setBackupsLoading(false);
      });
  }

  async function fetchBackups(accountId: string) {
    // Its answer would be dropped, so the spinner would never stop.
    if (shownAccount.current !== accountId) return;
    setBackupsLoading(true);
    await requestBackups(accountId);
  }

  const loadBackups = useEffectEvent((accountId: string) => {
    void requestBackups(accountId);
  });

  // Reset during render when the account changes so one account never shows
  // another's backups. On a phone, a server at home is out of reach until the
  // player allows Nearby devices, and the list is read again once it is.
  const accountId = account?.account_id ?? null;
  const reachable = homeNetwork === null;
  const [readFor, setReadFor] = useState({ accountId: null as string | null, reachable: true });
  if (readFor.accountId !== accountId || readFor.reachable !== reachable) {
    setReadFor({ accountId, reachable });
    if (readFor.accountId !== accountId) {
      setRemoteBackups([]);
      setListed(false);
      setStorage(null);
    }
    if (accountId !== null && reachable) setErrorMessage(null);
    setBackupsLoading(accountId !== null && reachable);
  }

  useEffect(() => {
    shownAccount.current = accountId;
  }, [accountId]);

  useEffect(() => {
    restoreShown.current = restoreDialogOpen;
  }, [restoreDialogOpen]);

  // An automatic backup while the page is open shows in its list too.
  useEffect(() => {
    if (accountId && reachable) {
      loadBackups(accountId);
    }
  }, [accountId, reachable, autoUploads]);

  function showDone(message: string) {
    setErrorMessage(null);
    setStatusMessage(message);
  }

  /** Sends the step whose answer got lost again. */
  async function handleFinish() {
    await accountAction(async () => {
      await finish();
      return "Finished.";
    });
  }

  /** Leaves a sign-in whose answer got lost, as a sign-out does. */
  async function handleLeave() {
    await accountAction(async () => {
      await signOut();
      return null;
    });
  }

  /** Runs an action of the Account section, which shows what it did or why it failed. */
  async function accountAction(action: () => Promise<string | null>) {
    setAuthBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      const done = await action();
      if (done) setStatusMessage(done);
    } catch (error) {
      setErrorMessage(describeError(error));
    } finally {
      setAuthBusy(false);
    }
  }

  const handleSignOut = () =>
    accountAction(async () => {
      await signOut();
      setRecovering(false);
      return "Signed out of cloud backup.";
    });

  const handleUnlock = () =>
    accountAction(async () => {
      await unlock();
      return null;
    });

  const handleReclaim = () =>
    accountAction(async () => {
      await reclaimPc();
      return `This ${DEVICE} backs up as itself again.`;
    });

  async function handleReloadBackups() {
    if (!accountId) {
      return;
    }

    setErrorMessage(null);
    await fetchBackups(accountId);
  }

  async function handleCreateRemoteBackup() {
    setRemoteBackupBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);

    // The player may sign out or into another account meanwhile, whose page this answer is not for.
    const stillShown = () => shownAccount.current === accountId;
    try {
      const result = await uploadRemoteBackup();
      if (!stillShown()) return;
      setRemoteBackups((current) => {
        const next = [
          result.backup,
          ...current.filter((backup) => backup.id !== result.backup.id),
        ];
        if (accountId) {
          persistCachedBackups(accountId, next);
        }
        return next;
      });
      setStatusMessage(
        `Cloud backup uploaded with ${plural(result.payload_summary.games_count, "game")} and ${plural(result.payload_summary.sessions_count, "session")}.`,
      );
    } catch (error) {
      if (stillShown()) setErrorMessage(describeError(error));
    } finally {
      setRemoteBackupBusy(false);
    }

    // Past the backup limit or the space, the server removed the oldest ones.
    // A refusal too soon after the last backup shows that one.
    if (accountId) {
      await fetchBackups(accountId);
    }
  }

  async function handleRestoreRemoteBackup() {
    if (!restoreTarget) {
      return;
    }

    setRemoteBackupBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);
    setRestoreError(null);

    try {
      const result = await restoreRemoteBackup(restoreTarget.id, takeOver && takesOver);
      setRestoreDialogOpen(false);
      setRestoreTarget(null);
      setStatusMessage(await finishRestore("Cloud backup", result.restored_summary));
    } catch (error) {
      if (restoreShown.current) setRestoreError(describeError(error));
      else setErrorMessage(describeError(error));
    } finally {
      setRemoteBackupBusy(false);
    }
  }

  async function handleDeleteRemoteBackup() {
    if (!deleteTarget || !accountId) {
      return;
    }

    const target = deleteTarget;
    setRemoteBackupBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);

    const stillShown = () => shownAccount.current === accountId;
    try {
      await deleteBackup(target.id);
      if (!stillShown()) return;
      setRemoteBackups((current) => {
        const next = current.filter((backup) => backup.id !== target.id);
        persistCachedBackups(accountId, next);
        return next;
      });
      setStatusMessage("Cloud backup deleted.");
    } catch (error) {
      if (stillShown()) setErrorMessage(describeError(error));
    } finally {
      setDeleteDialogOpen(false);
      setRemoteBackupBusy(false);
    }

    await fetchBackups(accountId);
  }

  function openRestoreDialog(backup: CloudBackupRecord) {
    setRestoreTarget(backup);
    setRestoreDialogOpen(true);
    setRestoreError(null);
    setFreshInstall(null);
    setTakeOver(true);
    getThisPc()
      .then((pc) => setFreshInstall(pc.fresh))
      .catch(() => setFreshInstall(false));
  }

  function openDeleteDialog(backup: CloudBackupRecord) {
    setDeleteTarget(backup);
    setDeleteDialogOpen(true);
  }

  return (
    <div className="pb-16">
      <PageHeader overline={account ? `Signed in as ${account.username}` : "Optional"} title="Cloud">
        {initializing
          ? "Looking for a saved sign-in."
          : account
            ? `Backups are encrypted on this ${DEVICE} before they leave it. The server never sees your password or the keys that open them.`
            : locked
              ? "Your sign-in waits in the system's credential store until it is unlocked."
              : "Encrypted backups of your library on a server that you or a friend set up. Vaultime works fully without it."}
      </PageHeader>

      <div className="px-(--gutter)">
        {errorMessage && (
          <Notice tone="warning" className="mt-6">
            {errorMessage}
          </Notice>
        )}
        {statusMessage && <Notice className="mt-6">{statusMessage}</Notice>}
        {account && writerMoved && (
          <Notice tone="warning" className="mt-6">
            Another Vaultime now backs up as this {DEVICE}, so the server turned this one away. If this is the one
            you use, take its place back.
            <Button size="sm" onClick={() => void handleReclaim()} disabled={authBusy}>
              <ShieldCheck className="size-3.5" />
              This is the {DEVICE} I use
            </Button>
          </Notice>
        )}
        {locked && (
          <Notice tone="warning" className="mt-6">
            The system keeps its credential store locked, so Vaultime could not read the cloud sign-in of this{" "}
            {DEVICE} without asking, and cloud backups wait. Unlock asks for it.
            <Button size="sm" onClick={() => void handleUnlock()} disabled={authBusy}>
              <KeyRound className="size-3.5" />
              Unlock
            </Button>
          </Notice>
        )}
        {pending && (
          <Notice tone="warning" className="mt-6">
            {pendingText(pending)}
            <span className="flex gap-2">
              <Button size="sm" onClick={() => void handleFinish()} disabled={authBusy}>
                <RefreshCw className="size-3.5" />
                Finish
              </Button>
              {!account && (
                <Button size="sm" variant="ghost" onClick={() => void handleLeave()} disabled={authBusy}>
                  Leave
                </Button>
              )}
            </span>
          </Notice>
        )}
        {!account && signInEnded && (
          <Notice tone="warning" className="mt-6">
            This {DEVICE} is no longer signed in to the cloud server. The server ends a sign-in that went 30 days
            without reaching it, after a new password, or when another device removed this one. Sign in again to
            keep backing up.
          </Notice>
        )}
        {account && <HomeNetworkNotice className="mt-6" />}

        {!account && (locked || pending) ? null : !account && oldAccount ? (
          <PageSection
            title="Move your account"
            description={`This ${DEVICE} is signed in to ${oldAccount.username} on ${formatServerAddress(oldAccount.server)} with an older Vaultime. Choose a new password to keep the account and its backups. Your other ${ANY_DEVICE}s then sign in with it.`}
          >
            <MoveAccountForm oldAccount={oldAccount} onDone={showDone} />
          </PageSection>
        ) : !account ? (
          <>
            {PHONE && <JoinByCodeSection onDone={showDone} />}

            <PageSection
              title="Your server"
              description="Cloud backup runs on a Vaultime server that you or a friend set up, on a rented server or a NAS at home."
            >
              <ServerForm />
            </PageSection>

            {server &&
              (recovering ? (
                <PageSection
                  title="Set a new password"
                  description="With the recovery key Vaultime showed when you made the account. Your backups stay as they are."
                >
                  <RecoverForm server={server.address} onDone={showDone} />
                  <Button variant="ghost" size="sm" className="mt-4" onClick={() => setRecovering(false)}>
                    Back to sign in
                  </Button>
                </PageSection>
              ) : (
                <PageSection title="Sign in" description="With an account you already have on this server.">
                  <SignInForm server={server.address} onDone={showDone} />
                  <Button variant="ghost" size="sm" className="mt-4" onClick={() => setRecovering(true)}>
                    Forgot your password?
                  </Button>
                </PageSection>
              ))}

            {server?.signups_open && !recovering && (
              <PageSection
                title="Create an account"
                description="Your password opens your backups, so only your own devices can read them. Vaultime then shows a recovery key to keep."
              >
                <SignUpForm server={server.address} codeRequired={server.signup_code_required} onDone={showDone} />
              </PageSection>
            )}
          </>
        ) : (
          <>
            <PageSection
              title="Backups"
              description="Kept on the server for this account. Past the backup limit, or when the space is full, a new backup replaces the oldest ones."
            >
              <PageRow
                label="Back up automatically"
                htmlFor="cloud-auto-backup"
                hint={
                  PHONE
                    ? `When Vaultime opens and while it stays open, at most every ${PHONE_CLOUD_BACKUP_INTERVAL_MS / MINUTE_MS} minutes, once something changed.`
                    : `After you play, at most every ${AFTER_PLAY_EVERY}, and once a day.`
                }
              >
                <Switch
                  id="cloud-auto-backup"
                  checked={autoBackup}
                  onCheckedChange={(checked) =>
                    setAutoBackup(checked).catch((error: unknown) => setErrorMessage(describeError(error)))
                  }
                />
              </PageRow>
              {autoBackup && autoBackupError && !writerMoved && (
                <Notice tone="warning" className="my-4">
                  The last automatic backup failed: {autoBackupError}
                </Notice>
              )}
              {autoMergeError && (
                <Notice tone="warning" className="my-4">
                  Bringing in the newer backups of your other {ANY_DEVICE}s failed: {autoMergeError}
                </Notice>
              )}

              {storage && (
                <PageRow
                  label="Space used"
                  hint="Artwork is stored once for all backups, so a new backup adds little more than your history."
                >
                  <span className="text-sm tabular-nums">
                    {formatByteSize(storage.backup_bytes + storage.artwork_bytes)} of{" "}
                    {formatByteSize(storage.limit_bytes)}
                  </span>
                </PageRow>
              )}
              {storage?.cleanup_failing_secs != null && (
                <Notice tone="warning" className="my-4">
                  The server&apos;s hourly cleanup of this account has failed for{" "}
                  {formatHoursShort(Math.max(storage.cleanup_failing_secs * SECOND_MS, MINUTE_MS))}, so old backups
                  and images it no longer needs stay, and the space may run out. Whoever runs the server finds why in
                  its log.
                </Notice>
              )}

              <div className="mt-6 flex flex-wrap gap-3">
                <Button onClick={() => void handleCreateRemoteBackup()} disabled={remoteBackupBusy}>
                  {remoteBackupBusy ? <Loader2 className="size-4 animate-spin" /> : <HardDriveUpload className="size-4" />}
                  Back up now
                </Button>
                <Button
                  variant="outline"
                  onClick={() => void handleReloadBackups()}
                  disabled={backupsLoading || remoteBackupBusy}
                >
                  <RefreshCw className="size-4" />
                  Reload
                </Button>
              </div>

              <div className="mt-6">
                {backupsLoading ? (
                  <p className="flex items-center gap-2 py-3 text-sm text-faint">
                    <Loader2 className="size-4 animate-spin" />
                    Loading backups
                  </p>
                ) : remoteBackups.length === 0 ? (
                  listed && <p className="py-3 text-sm text-faint">No backups on the server yet.</p>
                ) : (
                  remoteBackups.map((backup) => (
                    <BackupRow
                      key={backup.id}
                      backup={backup}
                      thisDeviceId={deviceId}
                      busy={remoteBackupBusy}
                      onRestore={() => openRestoreDialog(backup)}
                      onDelete={() => openDeleteDialog(backup)}
                    />
                  ))
                )}
              </div>
            </PageSection>

            <RegisteredPcsSection onListError={setErrorMessage} />

            <PageSection title="Account">
              <PageRow label="Username">{account.username}</PageRow>
              <PageRow label="Server">
                <span className="font-mono text-sm">{formatServerAddress(account.server)}</span>
              </PageRow>
              <div className="mt-4 flex flex-wrap gap-2">
                <Button variant="outline" size="sm" onClick={() => setPasswordDialogOpen(true)} disabled={authBusy}>
                  <KeyRound className="size-3.5" />
                  Change password
                </Button>
                <Button variant="outline" size="sm" onClick={() => setRecoveryDialogOpen(true)} disabled={authBusy}>
                  <ShieldCheck className="size-3.5" />
                  New recovery key
                </Button>
                <Button variant="ghost" size="sm" onClick={() => void handleSignOut()} disabled={authBusy}>
                  <LogOut className="size-3.5" />
                  Sign out
                </Button>
                <Button variant="destructive" size="sm" onClick={() => setDeleteAccountOpen(true)} disabled={authBusy}>
                  <Trash2 className="size-3.5" />
                  Delete account
                </Button>
              </div>
            </PageSection>
          </>
        )}

        <PageSection title="Protection">
          <PageRow label="Password" hint={`Stretched on this ${DEVICE}, so the server never sees it.`}>
            Argon2id
          </PageRow>
          <PageRow label="Encryption" hint={`With your account's key, before the backup leaves this ${DEVICE}.`}>
            XChaCha20-Poly1305
          </PageRow>
          <PageRow label="Checksums" hint="The server checks every upload before it accepts it.">
            SHA-256
          </PageRow>
        </PageSection>
      </div>

      <NewRecoveryKeyDialog open={recoveryDialogOpen} onOpenChange={setRecoveryDialogOpen} />

      <DeleteAccountDialog
        open={deleteAccountOpen}
        onOpenChange={setDeleteAccountOpen}
        onDeleted={() => {
          setRecovering(false);
          showDone(`Your account is deleted, and this ${DEVICE} is signed out of cloud backup.`);
        }}
      />

      <ChangePasswordDialog
        open={passwordDialogOpen}
        onOpenChange={setPasswordDialogOpen}
        onChanged={(signedOutOthers) =>
          showDone(signedOutOthers ? `Password changed. Your other ${ANY_DEVICE}s are signed out.` : "Password changed.")
        }
      />

      <RestoreBackupDialog
        open={restoreDialogOpen}
        onOpenChange={(open) => {
          setRestoreDialogOpen(open);
          if (!open) {
            setRestoreTarget(null);
          }
        }}
        target={restoreTarget}
        takesOver={takesOver}
        ready={freshInstall !== null}
        takeOver={takeOver}
        onTakeOverChange={setTakeOver}
        busy={remoteBackupBusy}
        error={restoreError}
        onRestore={() => void handleRestoreRemoteBackup()}
        onCancel={() => setRestoreDialogOpen(false)}
      />

      <DeleteBackupDialog
        open={deleteDialogOpen}
        onOpenChange={setDeleteDialogOpen}
        target={deleteTarget}
        busy={remoteBackupBusy}
        onDelete={() => void handleDeleteRemoteBackup()}
      />
    </div>
  );
}

/** What the Cloud page says of a step whose answer got lost. */
function pendingText({ step, server, username }: PendingStep) {
  const where = `${username} on ${formatServerAddress(server)}`;
  const what = {
    sign_up: `Creating the account ${where}`,
    move: `Moving the account ${where}`,
    sign_in: `Signing in to ${where}`,
    recover: `Setting a new password for ${where}`,
    new_password: "The new password",
    new_recovery_key: "The new recovery key",
    delete_account: "Deleting the account",
  }[step];
  return `${what} is not finished, as the server's answer got lost. Finish sends it again once the server answers, and the server makes it only once.`;
}
