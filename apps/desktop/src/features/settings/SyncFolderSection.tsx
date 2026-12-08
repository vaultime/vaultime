// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef, useState } from "react";
import { ArchiveRestore, FolderSync, GitMerge } from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useLibrary } from "@/features/library/library-context";
import { MergeDialog } from "@/features/settings/MergeDialog";
import { RestorePreview } from "@/features/settings/RestorePreview";
import { useSettings } from "@/features/settings/settings-context";
import { useSyncFolder } from "@/features/settings/sync-folder-context";
import { useFinishRestore } from "@/features/settings/use-finish-restore";
import { SYNC_BACKUP_KEEP } from "@/lib/constants";
import { backupHint } from "@/lib/merge";
import { ANY_DEVICE, DEVICE, openFileDialog } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import { formatLongDate } from "@/lib/time";
import type { AutoMerge, FolderPc, LocalBackupSummary, MergePreview } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { numberWords } from "@/lib/words";

/** What the row of a PC in the sync folder says about it. */
function pcHint(pc: FolderPc, waiting: AutoMerge | undefined): string {
  if (pc.this_pc) {
    return `Backup of ${formatLongDate(pc.backup_created_at)}. Keeps the newest ${numberWords(SYNC_BACKUP_KEEP)}.`;
  }
  return backupHint(pc, waiting);
}

/**
 * Lets go of the copy a merge or restore preview put together. The hourly
 * merge leaves a PC out while its preview is open, so every way out of a
 * preview lets it go, and one that could not go says why through
 * `onError` while Settings is open.
 */
function letGo(deviceId: string, onError?: (message: string) => void): Promise<void> {
  return api.discardSyncMerge(deviceId).catch((error: unknown) => onError?.(describeError(error)));
}

/** The sync folder: where it is, the backups of this PC and the others in it, their merges and restores. */
export function SyncFolderSection({ onError }: { onError: (message: string | null) => void }) {
  const { sessions, refresh } = useLibrary();
  const { get } = useSettings();
  const finishRestore = useFinishRestore();
  const { waiting } = useSyncFolder();
  const autoBackup = get(SETTINGS.autoBackup);
  const [folder, setFolder] = useState<string | null>(null);
  const [pcs, setPcs] = useState<FolderPc[]>([]);
  // Why the folder cannot be read now, said in place of its backups.
  const [problem, setProblem] = useState<string | null>(null);
  // What is being read or changed: the folder, or a PC's merge or restore.
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [pending, setPending] = useState<{ deviceId: string; preview: MergePreview } | null>(null);
  const [restoring, setRestoring] = useState<{ deviceId: string; summary: LocalBackupSummary } | null>(null);
  // Taking over the backup's PC is right when this PC is that one set up again.
  const [takeOver, setTakeOver] = useState(true);
  // The PCs whose previews are open, let go when Settings closes, and null once it closed.
  const open = useRef<string[] | null>([]);
  useEffect(() => {
    open.current = [restoring?.deviceId, pending?.deviceId].filter((id) => id !== undefined);
  }, [restoring, pending]);
  useEffect(
    () => () => {
      open.current?.forEach((id) => void letGo(id));
      open.current = null;
    },
    [],
  );

  // Read again whenever the sessions or the merges that wait change, as a
  // merge changes what is due and a newer backup that waits needs its row.
  useEffect(() => {
    let cancelled = false;
    const listed = api.listSyncFolderPcs().then(
      (found): [FolderPc[], string | null] => [found, null],
      (error: unknown): [FolderPc[], string | null] => [[], describeError(error)],
    );
    Promise.all([api.getSyncFolder(), listed])
      .then(([nextFolder, [nextPcs, nextProblem]]) => {
        if (cancelled) return;
        setFolder(nextFolder);
        setPcs(nextPcs);
        setProblem(nextProblem);
      })
      .catch((error) => {
        if (!cancelled) onError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [sessions, waiting, onError]);

  async function run(key: string, task: () => Promise<void>) {
    try {
      setBusy(key);
      onError(null);
      setMessage(null);
      await task();
    } catch (error) {
      onError(describeError(error));
    } finally {
      setBusy(null);
    }
  }

  const choose = () =>
    run("folder", async () => {
      const picked = await openFileDialog({ multiple: false, directory: true, title: "Choose the sync folder" });
      if (typeof picked !== "string") return;
      setFolder(await api.setSyncFolder(picked));
      const found = await api.listSyncFolderPcs();
      setPcs(found);
      setProblem(null);
      // A PC that played nothing yet copies nothing, so a new one can restore first.
      setMessage(
        found.some((pc) => pc.this_pc)
          ? `A backup of this ${DEVICE} is in the folder now. Choose the same folder on your other ${ANY_DEVICE}s.`
          : `Once you play, a backup of this ${DEVICE} goes into the folder. Choose the same folder on your other ${ANY_DEVICE}s.`,
      );
    });

  async function closeRestore() {
    if (!restoring) return;
    setRestoring(null);
    await letGo(restoring.deviceId, onError);
  }

  const stop = () =>
    run("folder", async () => {
      await closeRestore();
      await api.setSyncFolder(null);
      setFolder(null);
      setPcs([]);
      setProblem(null);
      setMessage(`The backups stay in the folder. New ones stay on this ${DEVICE}.`);
    });

  const merge = (pc: FolderPc) =>
    run(`merge:${pc.device_id}`, async () => {
      await closeRestore();
      const preview = await api.previewSyncMerge(pc.device_id);
      if (!open.current) return letGo(pc.device_id);
      setPending({ deviceId: pc.device_id, preview });
    });

  const inspect = (pc: FolderPc) =>
    run(`restore:${pc.device_id}`, async () => {
      await closeRestore();
      const summary = await api.inspectSyncBackup(pc.device_id);
      if (!open.current) return letGo(pc.device_id);
      setRestoring({ deviceId: pc.device_id, summary });
      setTakeOver(true);
    });

  const restore = () =>
    run("restore", async () => {
      if (!restoring) return;
      // Only a takeover the preview offered, as in the other restores.
      const offered = Boolean(restoring.summary.continues_as);
      const summary = await api.restoreSyncBackup(restoring.deviceId, takeOver && offered);
      setRestoring(null);
      setMessage(await finishRestore("Backup", summary));
    });

  // Why this PC's newest backup did not reach the folder, which the others then lack.
  const copyProblem = pcs.find((pc) => pc.problem)?.problem;

  return (
    <PageSection title="Sync folder" description={`Your ${ANY_DEVICE}s share backups and play through a folder that syncs.`}>
      <PageRow
        label={
          <>
            Folder
            <span className="mt-1 block font-mono text-xs break-all text-soft">{folder ?? "Not set"}</span>
          </>
        }
        hint={`Choose the same folder on every ${ANY_DEVICE}.`}
      >
        <span className="flex gap-2">
          <Button variant="outline" size="sm" onClick={choose} disabled={busy !== null}>
            <FolderSync className="size-3.5" />
            {folder ? "Change" : "Choose"}
          </Button>
          {folder && (
            <Button variant="ghost" size="sm" onClick={stop} disabled={busy !== null}>
              Stop
            </Button>
          )}
        </span>
      </PageRow>
      {folder && !autoBackup && (
        <Notice tone="warning" className="mt-4">
          Automatic backups are off, so no new backup of this {DEVICE} reaches the folder.
        </Notice>
      )}
      {pcs.map((pc) => {
        // Merged by hand since the last check, it waits no more.
        const waits = pc.newer
          ? waiting.find((merge) => merge.device_id === pc.device_id && merge.backup_id === pc.backup_id)
          : undefined;
        // Read with the buttons, which repeat on every row.
        const name = <span className="sr-only"> {pc.name ?? (pc.this_pc ? `this ${DEVICE}` : `another ${ANY_DEVICE}`)}</span>;
        return (
          <PageRow
            key={pc.device_id}
            label={pc.this_pc ? `${pc.name ?? `This ${DEVICE}`}, this ${DEVICE}` : (pc.name ?? `Another ${ANY_DEVICE}`)}
            hint={pcHint(pc, waits)}
          >
            <span className="flex gap-2">
              {!pc.this_pc && (!pc.merged_before || waits) && (
                <Button variant="outline" size="sm" disabled={busy !== null} onClick={() => void merge(pc)}>
                  <GitMerge className="size-3.5" />
                  {busy === `merge:${pc.device_id}` ? "Reading…" : "Merge"}
                  {name}
                </Button>
              )}
              <Button variant="ghost" size="sm" disabled={busy !== null} onClick={() => void inspect(pc)}>
                <ArchiveRestore className="size-3.5" />
                {busy === `restore:${pc.device_id}` ? "Reading…" : "Restore"}
                {name}
              </Button>
            </span>
          </PageRow>
        );
      })}
      {folder && (problem ?? copyProblem) && (
        <Notice tone="warning" className="mt-4 [overflow-wrap:anywhere]">
          {problem ?? copyProblem}
        </Notice>
      )}
      {folder && !problem && pcs.length === 0 && <p className="py-3 text-sm text-faint">No backups in the folder yet.</p>}
      {message && <Notice className="mt-5">{message}</Notice>}
      {restoring && (
        <RestorePreview
          id="sync-take-over"
          summary={restoring.summary}
          takeOver={takeOver}
          busy={busy !== null}
          onTakeOverChange={setTakeOver}
          onRestore={restore}
          onCancel={() => void closeRestore()}
        />
      )}
      {pending && (
        <MergeDialog
          preview={pending.preview}
          readAgain={(trustNewKeys) => api.previewSyncMerge(pending.deviceId, trustNewKeys)}
          mergeWith={(choices, trustNewKeys) => api.mergeSyncBackup(pending.deviceId, choices, trustNewKeys)}
          onClose={() => {
            void letGo(pending.deviceId, onError);
            setPending(null);
          }}
          onMerged={(done) => {
            setPending(null);
            setMessage(done);
            refresh().catch(() => {});
          }}
        />
      )}
    </PageSection>
  );
}
