// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { ArchiveRestore, Loader2, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { TakeoverChoice } from "@/features/settings/TakeoverChoice";
import { formatSessionStart } from "@/lib/time";
import type { CloudBackupRecord } from "@/lib/types";
import { plural, whichPc } from "@/lib/words";
import { backupSize, backupSource, formatTimestamp } from "./backups";
import { ANY_DEVICE, DEVICE, PHONE } from "@/lib/platform";

/** One backup on the server, with buttons to restore or delete it. */
export function BackupRow({
  backup,
  thisDeviceId,
  busy,
  onRestore,
  onDelete,
}: {
  backup: CloudBackupRecord;
  thisDeviceId: string | null;
  busy: boolean;
  onRestore: () => void;
  onDelete: () => void;
}) {
  const madeOn = whichPc(backupSource(backup), thisDeviceId);
  return (
    // Under 30em, which grows with a phone's text, the time and the buttons
    // go on a line over the backup, so its name keeps room to read.
    <div className="@container border-b border-rule py-3.5 text-[max(1rem,var(--text-base))] last:border-b-0">
      <div className="grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-3 gap-y-2 @min-[30em]:flex @min-[30em]:gap-5">
        <span className="font-mono text-ui text-faint [overflow-wrap:anywhere] @min-[30em]:w-[20ch] @min-[30em]:shrink-0">
          {formatSessionStart(backup.uploaded_at)}
        </span>
        <div className="col-span-2 row-start-2 min-w-0 @min-[30em]:flex-1">
          <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
            <span className="text-row">{backup.label ?? "Backup"}</span>
            {backup.status !== "complete" && <Badge variant="amber">Not finished</Badge>}
          </div>
          <div className="mt-0.5 text-ui text-faint">
            {[
              backup.metadata_json && plural(backup.metadata_json.games_count, "game"),
              backup.metadata_json && plural(backup.metadata_json.sessions_count, "session"),
              backupSize(backup),
              madeOn && `made on ${madeOn}`,
            ]
              .filter(Boolean)
              .join(", ")}
          </div>
        </div>
        <div className="col-start-2 row-start-1 flex gap-1 justify-self-end @min-[30em]:shrink-0">
          <Button
            variant="ghost"
            size="sm"
            onClick={onRestore}
            disabled={busy || backup.status !== "complete"}
          >
            <ArchiveRestore className="size-3.5" />
            Restore
          </Button>
          <Button variant="ghost" size="sm" aria-label={`Delete ${backup.label ?? "backup"}`} onClick={onDelete} disabled={busy}>
            <Trash2 className="size-3.5" />
          </Button>
        </div>
      </div>
    </div>
  );
}

/** Asks before a backup from the server replaces this PC's history. */
export function RestoreBackupDialog({
  open,
  onOpenChange,
  target,
  takesOver,
  ready,
  takeOver,
  onTakeOverChange,
  busy,
  onRestore,
  onCancel,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  target: CloudBackupRecord | null;
  /** This PC has no history yet and the backup names another PC, which this one continues as if its ledger is sound. */
  takesOver: boolean;
  /** Whether it is known yet if this PC has history, so the choice above can be shown. */
  ready: boolean;
  /** The player keeps the takeover, checked by default. */
  takeOver: boolean;
  onTakeOverChange: (takeOver: boolean) => void;
  busy: boolean;
  onRestore: () => void;
  /** Closes the dialog and keeps the backup in it while it fades. */
  onCancel: () => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Restore this backup?</DialogTitle>
          <DialogDescription>It replaces the library, sessions, event logs and covers on this {DEVICE}.</DialogDescription>
        </DialogHeader>

        {target && (
          <div className="grid gap-3">
            <p className="text-row">
              {target.label ?? "Backup"}, uploaded {formatTimestamp(target.uploaded_at)}
            </p>
            <p className="text-sm text-soft tabular-nums">
              {target.metadata_json
                ? `${plural(target.metadata_json.games_count, "game")}, ${plural(target.metadata_json.sessions_count, "session")}`
                : "Contents unknown"}
            </p>
            {takesOver && (
              <TakeoverChoice
                id="cloud-take-over"
                takeover={null}
                checked={takeOver}
                disabled={busy}
                onCheckedChange={onTakeOverChange}
              >
                <p className="text-row">
                  This {DEVICE} has no history of its own yet, so it continues as the {ANY_DEVICE} that made this backup, as long as
                  the backup&apos;s ledger is sound.
                </p>
              </TakeoverChoice>
            )}
            <p className="text-ui leading-relaxed text-faint">
              The download is checked against its checksum first.
              {/* A phone tracks nothing live, so it needs no restart. */}
              {!PHONE &&
                " Close running games before you restore. Vaultime asks for a restart afterwards so tracking picks up cleanly."}
            </p>
          </div>
        )}

        <DialogFooter>
          <Button type="button" variant="ghost" onClick={onCancel}>
            Cancel
          </Button>
          <Button type="button" variant="destructive" onClick={onRestore} disabled={busy || !target || !ready}>
            {busy ? <Loader2 className="size-4 animate-spin" /> : <ArchiveRestore className="size-4" />}
            {busy ? "Restoring" : "Replace with this backup"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Asks before a backup is removed from the server. */
export function DeleteBackupDialog({
  open,
  onOpenChange,
  target,
  busy,
  onDelete,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  target: CloudBackupRecord | null;
  busy: boolean;
  onDelete: () => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>Delete this backup?</DialogTitle>
          <DialogDescription>
            {target?.label ?? "The backup"}, {target ? backupSize(target) : ""}, is removed from the server. Nothing on
            this {DEVICE} changes.
          </DialogDescription>
        </DialogHeader>

        <DialogFooter>
          <Button type="button" variant="ghost" onClick={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button type="button" variant="destructive" onClick={onDelete} disabled={busy || !target}>
            {busy ? <Loader2 className="size-4 animate-spin" /> : <Trash2 className="size-4" />}
            {busy ? "Deleting" : "Delete backup"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
