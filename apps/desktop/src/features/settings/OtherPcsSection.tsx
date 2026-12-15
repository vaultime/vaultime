// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useMemo, useRef, useState } from "react";
import { CloudDownload, FileArchive, FolderOpen } from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useLibrary } from "@/features/library/library-context";
import { ANY_DEVICE, BACKUP_FILES_TO_OPEN, CAN, DEVICE, openFile, openFileDialog } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { formatLongDate } from "@/lib/time";
import type { CloudPc, GameChoice, MergePreview, MergeSummary } from "@/lib/types";
import { isStandInPc } from "@/lib/devices";
import { backupHint } from "@/lib/merge";
import { countsAsPlay } from "@/lib/sessions";
import { describeError } from "@/lib/utils";
import { plural } from "@/lib/words";
import { MergeDialog } from "./MergeDialog";


/** A merge on its way: its preview and where it reads again and merges. */
interface PendingMerge {
  preview: MergePreview;
  readAgain: (trustNewKeys: boolean) => Promise<MergePreview>;
  mergeWith: (choices: GameChoice[], trustNewKeys: boolean) => Promise<MergeSummary>;
  /** What to do when the dialog closes without a merge. */
  dismiss?: () => void;
  /** What to do once the dialog closed, with a merge or without. */
  release?: () => void;
  fromCloud?: boolean;
}

/** Other PCs whose sessions are here, and merging in another one's backup, from a folder or the cloud. */
export function OtherPcsSection() {
  const { devices, thisDeviceId, sessions, refresh } = useLibrary();
  const cloud = useCloudSession();
  const [pending, setPending] = useState<PendingMerge | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cloudPcs, setCloudPcs] = useState<CloudPc[] | null>(null);
  const [cloudError, setCloudError] = useState<string | null>(null);
  const cloudReady = cloud.enabled && cloud.account !== null;
  // The open preview, let go when Settings closes, and false once it closed.
  const open = useRef<PendingMerge | null | false>(null);
  useEffect(() => {
    open.current = pending;
  }, [pending]);
  useEffect(
    () => () => {
      if (open.current) {
        open.current.dismiss?.();
        open.current.release?.();
      }
      open.current = false;
    },
    [],
  );

  // A device shows while it holds sessions here, and counts those that are play.
  const others = useMemo(() => {
    const counts = new Map<string, number>();
    for (const session of sessions) {
      counts.set(session.device_id, (counts.get(session.device_id) ?? 0) + (countsAsPlay(session) ? 1 : 0));
    }
    return devices
      .filter((device) => device.id !== thisDeviceId && counts.has(device.id))
      .map((device) => ({ device, sessions: counts.get(device.id) ?? 0 }));
  }, [devices, thisDeviceId, sessions]);

  // Read again whenever the sessions change, as a merge changes what is due.
  const { listCloudPcs } = cloud;
  useEffect(() => {
    if (!cloudReady) return;
    let cancelled = false;
    listCloudPcs()
      .then((pcs) => {
        if (cancelled) return;
        setCloudPcs(pcs);
        setCloudError(null);
      })
      .catch((listError) => {
        if (!cancelled) setCloudError(describeError(listError));
      });
    return () => {
      cancelled = true;
    };
  }, [cloudReady, sessions, listCloudPcs]);

  async function pickBackup() {
    setError(null);
    setMessage(null);
    try {
      const selected = await openFileDialog({ multiple: false, directory: true, title: `Pick a backup of another ${ANY_DEVICE}` });
      if (typeof selected !== "string") return;
      setBusy("folder");
      setPending({
        preview: await api.previewMerge(selected),
        readAgain: (trustNewKeys) => api.previewMerge(selected, trustNewKeys),
        mergeWith: (choices, trustNewKeys) => api.mergeBackup(selected, choices, trustNewKeys),
      });
    } catch (pickError) {
      setError(describeError(pickError));
    } finally {
      setBusy(null);
    }
  }

  async function pickBackupFile() {
    setError(null);
    setMessage(null);
    // A phone copies the picked file through its cache, which may fail too.
    let release = () => {};
    try {
      const file = await openFile({ title: `Pick a backup file of another ${ANY_DEVICE}`, filters: BACKUP_FILES_TO_OPEN });
      if (!file) return;
      release = () => void file.release();
      setBusy("file");
      const preview = await api.previewMerge(file.path);
      if (open.current === false) return release();
      setPending({
        preview,
        readAgain: (trustNewKeys) => api.previewMerge(file.path, trustNewKeys),
        mergeWith: (choices, trustNewKeys) => api.mergeBackup(file.path, choices, trustNewKeys),
        release,
      });
    } catch (pickError) {
      release();
      setError(describeError(pickError));
    } finally {
      setBusy(null);
    }
  }

  async function mergeFromCloud(pc: CloudPc) {
    setError(null);
    setMessage(null);
    setBusy(pc.backup_id);
    try {
      const dismiss = () =>
        void cloud
          .discardCloudMerge(pc.backup_id)
          .catch((discardError) => setError(`The downloaded backup could not be cleared away: ${describeError(discardError)}`));
      const preview = await cloud.previewCloudMerge(pc.backup_id, false);
      if (open.current === false) return dismiss();
      setPending({
        preview,
        readAgain: (trustNewKeys) => cloud.previewCloudMerge(pc.backup_id, trustNewKeys),
        mergeWith: (choices, trustNewKeys) => cloud.mergeCloudBackup(pc.backup_id, choices, trustNewKeys),
        dismiss,
        fromCloud: true,
      });
    } catch (mergeError) {
      setError(describeError(mergeError));
    } finally {
      setBusy(null);
    }
  }

  return (
    <PageSection title={`Other ${ANY_DEVICE}s`} description={`Bring in play from another ${ANY_DEVICE}'s backup.`}>
      {others.map(({ device, sessions: count }) => (
        <PageRow
          key={device.id}
          label={device.name ?? device.id}
          hint={
            isStandInPc(device)
              ? "Its sessions came in a backup without its record."
              : device.merged_at
                ? `Merged ${formatLongDate(device.merged_at)}.`
                : "Came with a restored backup."
          }
        >
          <span className="text-soft tabular-nums">{plural(count, "session")}</span>
        </PageRow>
      ))}
      {cloudReady &&
        cloudPcs?.map((pc) => {
          const waiting = cloud.waitingMerges.find((merge) => merge.device_id === pc.device_id);
          const offer = !pc.merged_before || waiting !== undefined || pc.newer;
          return (
            <PageRow key={pc.device_id} label={`${pc.name ?? `Another ${ANY_DEVICE}`} in the cloud`} hint={backupHint(pc, waiting)}>
              {offer && (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void mergeFromCloud(pc)}
                >
                  <CloudDownload className="size-3.5" />
                  {busy === pc.backup_id ? "Downloading…" : pc.merged_before && !waiting ? "Merge now" : "Merge"}
                  <span className="sr-only"> {pc.name ?? `another ${ANY_DEVICE}`}</span>
                </Button>
              )}
            </PageRow>
          );
        })}
      {cloudReady && cloudError && <Notice tone="warning">The cloud backups of other {ANY_DEVICE}s could not be read: {cloudError}</Notice>}
      {(CAN.useFiles || CAN.saveFiles) && (
        <PageRow
          label={`Merge a backup of another ${ANY_DEVICE}`}
          hint={
            CAN.useFiles
              ? `Pick a backup folder made on the other ${ANY_DEVICE}, or a backup file such as a phone saves, to see what comes in.`
              : `Pick a backup file another ${ANY_DEVICE} saved to see what comes in.`
          }
        >
          {CAN.useFiles && (
            <Button variant="outline" size="sm" disabled={busy !== null} onClick={() => void pickBackup()}>
              <FolderOpen className="size-3.5" />
              {busy === "folder" ? "Reading…" : "Pick a folder"}
            </Button>
          )}
          <Button variant="outline" size="sm" disabled={busy !== null} onClick={() => void pickBackupFile()}>
            <FileArchive className="size-3.5" />
            {busy === "file" ? "Reading…" : "Pick a file"}
          </Button>
        </PageRow>
      )}
      {!CAN.useFiles && !cloudReady && (
        <p className="text-sm text-faint">
          Backups of your other {ANY_DEVICE}s come in once this {DEVICE} pairs with one of them under Devices at home, or
          from the cloud once cloud backup is on.
        </p>
      )}
      {message && <Notice>{message}</Notice>}
      {error && <Notice tone="warning">{error}</Notice>}
      {pending && (
        <MergeDialog
          preview={pending.preview}
          readAgain={pending.readAgain}
          mergeWith={pending.mergeWith}
          fromCloud={pending.fromCloud}
          onClose={() => {
            pending.dismiss?.();
            pending.release?.();
            setPending(null);
          }}
          onMerged={(done) => {
            pending.release?.();
            setPending(null);
            setMessage(done);
            refresh().catch(() => {});
          }}
        />
      )}
    </PageSection>
  );
}
