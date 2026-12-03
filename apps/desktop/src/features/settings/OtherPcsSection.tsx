// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useMemo, useRef, useState } from "react";
import { CloudDownload, Laptop } from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useLibrary } from "@/features/library/library-context";
import { CAN, ANY_DEVICE, openFileDialog } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { formatLongDate } from "@/lib/time";
import type { CloudPc, GameChoice, MergePreview, MergeSummary } from "@/lib/types";
import { backupHint } from "@/lib/merge";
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
  fromCloud?: boolean;
}

/** Other PCs whose sessions are here, and merging in another one's backup, from a folder or the cloud. */
export function OtherPcsSection({ onError }: { onError: (message: string | null) => void }) {
  const { devices, thisDeviceId, sessions, refresh } = useLibrary();
  const cloud = useCloudSession();
  const [pending, setPending] = useState<PendingMerge | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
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
      if (open.current) open.current.dismiss?.();
      open.current = false;
    },
    [],
  );

  const others = useMemo(() => {
    const counts = new Map<string, number>();
    for (const session of sessions) counts.set(session.device_id, (counts.get(session.device_id) ?? 0) + 1);
    return devices
      .filter((device) => device.id !== thisDeviceId && (counts.get(device.id) ?? 0) > 0)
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
      .catch((error) => {
        if (!cancelled) setCloudError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [cloudReady, sessions, listCloudPcs]);

  async function pickBackup() {
    onError(null);
    setMessage(null);
    const selected = await openFileDialog({ multiple: false, directory: true, title: `Pick a backup of another ${ANY_DEVICE}` });
    if (typeof selected !== "string") return;
    setBusy("file");
    try {
      setPending({
        preview: await api.previewMerge(selected),
        readAgain: (trustNewKeys) => api.previewMerge(selected, trustNewKeys),
        mergeWith: (choices, trustNewKeys) => api.mergeBackup(selected, choices, trustNewKeys),
      });
    } catch (error) {
      onError(describeError(error));
    } finally {
      setBusy(null);
    }
  }

  async function mergeFromCloud(pc: CloudPc) {
    onError(null);
    setMessage(null);
    setBusy(pc.backup_id);
    try {
      const dismiss = () => void cloud.discardCloudMerge(pc.backup_id).catch(() => {});
      const preview = await cloud.previewCloudMerge(pc.backup_id, false);
      if (open.current === false) return dismiss();
      setPending({
        preview,
        readAgain: (trustNewKeys) => cloud.previewCloudMerge(pc.backup_id, trustNewKeys),
        mergeWith: (choices, trustNewKeys) => cloud.mergeCloudBackup(pc.backup_id, choices, trustNewKeys),
        dismiss,
        fromCloud: true,
      });
    } catch (error) {
      onError(describeError(error));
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
          hint={device.merged_at ? `Merged ${formatLongDate(device.merged_at)}.` : "Came with a restored backup."}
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
      {CAN.useFiles ? (
        <PageRow
          label={`Merge a backup of another ${ANY_DEVICE}`}
          hint={`Pick a backup made on the other ${ANY_DEVICE} to see what comes in.`}
        >
          <Button variant="outline" size="sm" disabled={busy !== null} onClick={() => void pickBackup()}>
            <Laptop className="size-3.5" />
            {busy === "file" ? "Reading…" : "Pick a backup"}
          </Button>
        </PageRow>
      ) : (
        !cloudReady && (
          <p className="text-sm text-faint">
            Backups of your other {ANY_DEVICE}s come in from the cloud, once cloud backup is on.
          </p>
        )
      )}
      {message && <Notice>{message}</Notice>}
      {pending && (
        <MergeDialog
          preview={pending.preview}
          readAgain={pending.readAgain}
          mergeWith={pending.mergeWith}
          fromCloud={pending.fromCloud}
          onClose={() => {
            pending.dismiss?.();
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
