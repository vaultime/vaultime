// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type FormEvent, useState } from "react";
import { KeyRound } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { ANY_DEVICE } from "@/lib/platform";
import { openSyncFolderWithRecoveryKey } from "@/lib/tauri";
import { describeError } from "@/lib/utils";
import { SlowStep } from "@/features/settings/SlowStep";
import { type StartStep, useOwnSteps } from "@/features/settings/step-calls";

/**
 * Opens a sync folder another PC encrypted with the folder's recovery key,
 * which works with every other PC switched off.
 */
export function RecoveryKeyOpenDialog({
  open,
  steps,
  onOpenChange,
  onOpened,
}: {
  open: boolean;
  /** The section's count of the core steps it waits for. */
  steps: StartStep;
  onOpenChange: (open: boolean) => void;
  onOpened: () => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>{open && <RecoveryKeyOpen steps={steps} onOpened={onOpened} />}</DialogContent>
    </Dialog>
  );
}

function RecoveryKeyOpen({ steps, onOpened }: { steps: StartStep; onOpened: () => void }) {
  const [typed, setTyped] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const track = useOwnSteps(steps);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setProblem(null);
    try {
      await track(() => openSyncFolderWithRecoveryKey(typed));
      onOpened();
    } catch (error) {
      setProblem(describeError(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form onSubmit={submit} className="contents">
      <DialogHeader>
        <DialogTitle>Use the recovery key</DialogTitle>
        <DialogDescription>
          Type the recovery key of the sync folder, the one that showed when a {ANY_DEVICE} of yours encrypted it
          or last changed its key. It is not the recovery key of a cloud account.
        </DialogDescription>
      </DialogHeader>
      <Field id="folder-recovery-key" label="Recovery key of the sync folder" problem={problem}>
        <Input
          id="folder-recovery-key"
          className="font-mono uppercase"
          autoComplete="off"
          spellCheck={false}
          autoCapitalize="characters"
          value={typed}
          onChange={(event) => setTyped(event.target.value)}
        />
      </Field>
      <SlowStep running={busy} />
      <DialogFooter>
        <DialogClose render={<Button type="button" variant="ghost" />}>Cancel</DialogClose>
        <Button type="submit" disabled={busy || !typed.trim()}>
          <KeyRound className="size-4" />
          {busy ? "Opening…" : "Open"}
        </Button>
      </DialogFooter>
    </form>
  );
}
