// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState, type ReactNode } from "react";
import { Download, FileArchive, Loader2, Upload } from "lucide-react";
import { ErrorLine } from "@/components/layout/ErrorLine";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useLibrary } from "@/features/library/library-context";
import { useSettings } from "@/features/settings/settings-context";
import { RestorePreview } from "@/features/settings/RestorePreview";
import { useFinishRestore } from "@/features/settings/use-finish-restore";
import { AUTO_BACKUP_KEEP } from "@/lib/constants";
import { CAN, MAC, openFile, openFileDialog, openPrivacySettings, saveFile, type OpenedFile } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import { formatSessionStart, toDayKey } from "@/lib/time";
import type { BackupSnapshot, LocalBackupSummary } from "@/lib/types";
import { cn, describeError } from "@/lib/utils";
import { capitalize, numberWords, whichPc } from "@/lib/words";

/** What a backup file is saved as. */
const BACKUP_FILE = [{ name: "Vaultime backup", extensions: ["zip"] }];
/**
 * What the phone's picker offers to restore: zip files, also under the older
 * types Windows uploads them with to a cloud drive, and files whose provider
 * names no type.
 */
const BACKUP_FILE_TYPES = [
  {
    name: "Vaultime backup",
    extensions: ["zip", "application/x-zip-compressed", "application/x-zip", "application/octet-stream"],
  },
];

async function chooseFolder(title: string): Promise<string | null> {
  const selected = await openFileDialog({ multiple: false, directory: true, title });
  return typeof selected === "string" ? selected : null;
}

/** What the settings page read for the section when it opened, with why a read failed. */
export interface BackupsRead {
  autoBackup: boolean;
  folder: string;
  snapshots: BackupSnapshot[];
  folderError: string | null;
  snapshotsError: string | null;
}

/**
 * Automatic backups, saving and restoring a backup folder or file, and the
 * backups so far. A phone, which picks no folders, saves and restores one
 * file only.
 */
export function LocalBackupsSection({
  initial,
  start,
  onError,
}: {
  /** What the settings page read when it opened. */
  initial: BackupsRead;
  /** Saves a backup right away, as asked for from the command palette. */
  start: boolean;
  onError: (message: string | null) => void;
}) {
  const { thisDeviceId } = useLibrary();
  const { get, save, reloads } = useSettings();
  const finishRestore = useFinishRestore();
  const [autoBackup, setAutoBackup] = useState(initial.autoBackup);
  // A restore replaces the setting, and the switch takes the restored one.
  const [seenReloads, setSeenReloads] = useState(reloads);
  if (reloads !== seenReloads) {
    setSeenReloads(reloads);
    setAutoBackup(get(SETTINGS.autoBackup));
  }
  const [folder, setFolder] = useState(initial.folder);
  const [folderError, setFolderError] = useState(initial.folderError);
  const [snapshots, setSnapshots] = useState(initial.snapshots);
  const [snapshotsError, setSnapshotsError] = useState(initial.snapshotsError);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<ReactNode>(null);
  const [restorePreview, setRestorePreview] = useState<LocalBackupSummary | null>(null);
  // On a phone, the copy of the picked file the preview reads.
  const [opened, setOpened] = useState<OpenedFile | null>(null);
  // Taking over the backup's PC is right when this PC is that one set up again.
  const [takeOver, setTakeOver] = useState(true);

  async function changeAutoBackup(next: boolean) {
    setAutoBackup(next);
    try {
      await save(SETTINGS.autoBackup, next);
    } catch (saveError) {
      setAutoBackup(!next);
      onError(describeError(saveError));
    }
  }

  async function run(task: () => Promise<void>) {
    try {
      setBusy(true);
      onError(null);
      setMessage(null);
      await task();
    } catch (backupError) {
      onError(describeError(backupError));
    } finally {
      setBusy(false);
    }
  }

  function closePreview() {
    setRestorePreview(null);
    void opened?.release();
    setOpened(null);
  }

  const exportBackup = () =>
    run(async () => {
      let savedTo: string | null;
      if (CAN.useFiles) {
        const picked = await chooseFolder("Choose where to save the backup");
        if (!picked) return;
        savedTo = (await api.exportLocalBackup(picked)).backup_path;
      } else {
        const defaultPath = `vaultime-backup-${toDayKey(new Date())}.zip`;
        let checksum = "";
        savedTo = await saveFile({ defaultPath, filters: BACKUP_FILE }, async (path) => {
          checksum = (await api.exportBackupFile(path)).overall_checksum;
        });
        if (!savedTo) return;
        // Only a file that arrived, under the name the player gave it.
        await api.recordSavedBackup(checksum, savedTo);
      }
      setMessage(
        <span>
          Saved to <span className="font-mono [overflow-wrap:anywhere]">{savedTo}</span>
        </span>,
      );
      closePreview();
      setSnapshots(await api.listBackupSnapshots());
    });

  async function listAgain() {
    try {
      setSnapshots(await api.listBackupSnapshots());
      setSnapshotsError(null);
    } catch (listError) {
      setSnapshotsError(describeError(listError));
    }
  }

  // Started outside the effect, so its folder dialog opens once the page is there.
  useEffect(() => {
    if (!start) return;
    const timer = setTimeout(() => void exportBackup());
    return () => clearTimeout(timer);
    // Once per request.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [start]);

  const changeFolder = () =>
    run(async () => {
      const picked = await chooseFolder("Choose where automatic backups go");
      if (!picked) return;
      await save(SETTINGS.autoBackupFolder, picked);
      setFolder(await api.getAutoBackupFolder());
      setFolderError(null);
    });

  const chooseRestore = (from: "folder" | "file") =>
    run(async () => {
      if (from === "folder") {
        const picked = await chooseFolder("Choose a Vaultime backup folder");
        if (!picked) return;
        closePreview();
        setRestorePreview(await api.inspectLocalBackup(picked));
      } else {
        const filters = CAN.useFiles ? BACKUP_FILE : BACKUP_FILE_TYPES;
        const file = await openFile({ title: "Choose a Vaultime backup file", filters });
        if (!file) return;
        closePreview();
        try {
          setRestorePreview(await api.inspectLocalBackup(file.path));
          setOpened(file);
        } catch (inspectError) {
          await file.release();
          throw inspectError;
        }
      }
      setTakeOver(true);
    });

  const restore = () =>
    run(async () => {
      if (!restorePreview) return;
      // Only a takeover the preview offered, as in the cloud restore.
      const offered = Boolean(restorePreview.continues_as);
      const summary = await api.importLocalBackup(restorePreview.backup_path, takeOver && offered);
      closePreview();
      setMessage(await finishRestore("Backup", summary));
      setSnapshots(await api.listBackupSnapshots());
    });

  return (
    <PageSection
      title="Local backups"
      description={
        CAN.useFiles
          ? "Folders with your games, sessions and artwork."
          : "One file with your games, sessions and artwork, saved where you pick."
      }
    >
      {CAN.useFiles && (
        <>
          <PageRow
            label="Back up automatically"
            htmlFor="auto-backup"
            hint={`Once a day and when Vaultime quits. Keeps the newest ${numberWords(AUTO_BACKUP_KEEP)}.`}
          >
            <Switch id="auto-backup" checked={autoBackup} onCheckedChange={(checked) => void changeAutoBackup(checked)} />
          </PageRow>
          <PageRow
            label={
              <>
                Automatic backups go to
                {folderError === null ? (
                  <span className="mt-1 block font-mono text-xs break-all text-soft">{folder || "Not set"}</span>
                ) : (
                  <ErrorLine className="mt-1 text-xs">Vaultime could not read the folder: {folderError}</ErrorLine>
                )}
              </>
            }
            hint="Another drive keeps them safe if this one fails."
          >
            <Button variant="outline" size="sm" onClick={changeFolder} disabled={busy}>
              Change
            </Button>
          </PageRow>
        </>
      )}

      <div className={cn("flex flex-wrap gap-3", CAN.useFiles && "mt-6")}>
        <Button onClick={exportBackup} disabled={busy}>
          {busy ? <Loader2 className="size-4 animate-spin" /> : <Download className="size-4" />}
          Save a backup
        </Button>
        {CAN.useFiles && (
          <Button variant="outline" onClick={() => chooseRestore("folder")} disabled={busy}>
            <Upload className="size-4" />
            Restore from a backup
          </Button>
        )}
        {/* A backup saved as one file, like a phone's, on a PC too. */}
        <Button variant="outline" onClick={() => chooseRestore("file")} disabled={busy}>
          <FileArchive className="size-4" />
          Restore from a file
        </Button>
      </div>
      {message && <Notice className="mt-5">{message}</Notice>}

      {restorePreview && (
        <RestorePreview
          id="take-over"
          summary={restorePreview}
          takeOver={takeOver}
          busy={busy}
          onTakeOverChange={setTakeOver}
          onRestore={restore}
          onCancel={closePreview}
        />
      )}
      <h3 className="label-small mt-8 mb-1">History</h3>
      {snapshotsError !== null ? (
        <div className="flex flex-wrap items-center gap-3 py-3">
          <ErrorLine className="text-sm">Vaultime could not list the backups: {snapshotsError}</ErrorLine>
          <Button variant="outline" size="sm" onClick={() => void listAgain()}>
            Try again
          </Button>
        </div>
      ) : snapshots.length === 0 ? (
        <p className="py-3 text-sm text-faint">No backups saved or restored yet.</p>
      ) : (
        snapshots.map((snapshot) => {
          const madeOn = whichPc(snapshot.source_device_id, thisDeviceId);
          return (
            // Under 30em, which grows with a phone's text, the time goes on a line over the backup,
            // so its path keeps room. The path wraps where it must, so it shows whole.
            <div key={snapshot.id} className="@container border-b border-rule py-3 last:border-b-0">
              <div className="flex flex-col gap-1 @min-[30em]:flex-row @min-[30em]:items-baseline @min-[30em]:gap-5">
                <span className="font-mono text-ui text-faint [overflow-wrap:anywhere] @min-[30em]:w-[20ch] @min-[30em]:shrink-0">
                  {formatSessionStart(snapshot.created_at)}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="text-sm">{capitalize(snapshot.restore_point_label ?? "Local backup")}</div>
                  {madeOn && <div className="mt-0.5 text-xs text-faint">{capitalize(madeOn)}</div>}
                  {snapshot.remote_path && (
                    <div className="mt-0.5 font-mono text-xs text-faint [overflow-wrap:anywhere]">{snapshot.remote_path}</div>
                  )}
                  {/* macOS keeps the folder from Vaultime until the player allows it there. */}
                  {MAC && snapshot.refused_by_system && (
                    <Button
                      variant="outline"
                      size="sm"
                      className="mt-2"
                      onClick={() => void openPrivacySettings().catch((openError) => onError(describeError(openError)))}
                    >
                      Open Privacy settings
                    </Button>
                  )}
                </div>
              </div>
            </div>
          );
        })
      )}
    </PageSection>
  );
}
