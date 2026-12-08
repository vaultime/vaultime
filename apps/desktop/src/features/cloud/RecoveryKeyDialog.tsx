// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Check, Copy, Download } from "lucide-react";
import { HiddenSecret } from "@/components/layout/HiddenSecret";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { CAN, DEVICE, saveFile } from "@/lib/platform";
import { cloudSaveRecoveryKey, syncFolderSaveRecoveryKey } from "@/lib/tauri";
import { describeError } from "@/lib/utils";
import { useCloudSession } from "./cloud-context";

/** What a recovery key opens: a cloud account or a sync folder. */
export type RecoveryKind = "account" | "sync-folder";

/** What each kind of recovery key says, the name its save dialog offers and how the core saves it. */
const KINDS: Record<
  RecoveryKind,
  { title: string; opens: string; replaced: string; file: string; save: (path: string, key: string) => Promise<string> }
> = {
  account: {
    title: "Your recovery key",
    opens:
      "It sets a new password if you forget yours. Without the password, this key or a device signed in to the account nobody can open your backups, whoever runs the server included.",
    replaced: "Your earlier recovery key no longer works.",
    file: "Vaultime recovery key.txt",
    save: (path, key) => cloudSaveRecoveryKey(path, key),
  },
  "sync-folder": {
    title: "Recovery key of the sync folder",
    opens: `It opens the backups in the sync folder on a new ${DEVICE} when none of yours that use the folder is at hand. Without this key or a ${DEVICE} that has the folder's key nobody can open these backups, Vaultime included.`,
    replaced: "The earlier recovery key opens no new backups.",
    file: "Vaultime sync folder recovery key.txt",
    save: (path, key) => syncFolderSaveRecoveryKey(path, key),
  },
};

/**
 * A new recovery key, shown this once. It closes only once the player says
 * they saved it, as no one can show it again. The store keeps the window out
 * of shared screens while it shows, or the key stays hidden until the player
 * shows it anyway, and can be copied or saved meanwhile.
 */
export function RecoveryKeyDialog() {
  const { recoveryKey, dismissRecoveryKey } = useCloudSession();
  return (
    <Dialog open={recoveryKey !== null}>
      <DialogContent closable={false}>
        {/* The content unmounts when the dialog closes, so the next key starts unticked. */}
        {recoveryKey && (
          <RecoveryKeyContent
            key={recoveryKey.key}
            recoveryKey={recoveryKey.key}
            replaced={recoveryKey.replaced}
            exposed={recoveryKey.exposed}
            pending={recoveryKey.pending}
            onDone={dismissRecoveryKey}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

/** What the dialog says of a key that replaced another or that may not work yet. */
function keyNote(replaced: boolean, pending: boolean, replacedNote: string) {
  if (pending && replaced) {
    return " The server's answer got lost, so your earlier recovery key may still be the one that works. Keep both until you make a new key once the server answers.";
  }
  if (pending) return " The server's answer got lost, so it works only once Vaultime finished. Keep it anyway.";
  return replaced ? ` ${replacedNote}` : null;
}

/** A recovery key of `kind` shown once, with the tick that closes it. */
export function RecoveryKeyContent({
  recoveryKey,
  replaced,
  exposed,
  pending = false,
  onDone,
  kind = "account",
}: {
  recoveryKey: string;
  replaced: boolean;
  exposed: string | null;
  pending?: boolean;
  onDone: () => void;
  kind?: RecoveryKind;
}) {
  const text = KINDS[kind];
  const [saved, setSaved] = useState(false);
  const [shownAnyway, setShownAnyway] = useState(false);
  const [copied, setCopied] = useState(false);
  const [savedTo, setSavedTo] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function copy() {
    setError(null);
    try {
      await navigator.clipboard.writeText(recoveryKey);
      setCopied(true);
    } catch {
      setError("This system does not let Vaultime use the clipboard. Write the key down or save it as a file.");
    }
  }

  async function saveAsFile() {
    setError(null);
    try {
      const savedTo = await saveFile(
        { defaultPath: text.file, filters: [{ name: "Text", extensions: ["txt"] }] },
        (path) => text.save(path, recoveryKey),
      );
      if (savedTo) setSavedTo(savedTo);
    } catch (saveError) {
      setError(describeError(saveError));
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>{text.title}</DialogTitle>
        <DialogDescription>
          {text.opens} Vaultime shows it only this once.
          {keyNote(replaced, pending, text.replaced)}
        </DialogDescription>
      </DialogHeader>
      {exposed && !shownAnyway ? (
        <HiddenSecret reason={exposed} onShow={() => setShownAnyway(true)} />
      ) : (
        <div>
          <span className="sr-only">Recovery key</span>
          <p className="rounded-lg border border-hairline bg-ink/40 px-4 py-3 text-center font-mono text-base tracking-wide select-all">
            {recoveryKey}
          </p>
        </div>
      )}
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" onClick={() => void copy()}>
          {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
          {copied ? "Copied" : "Copy"}
        </Button>
        {CAN.saveFiles && (
          <Button variant="outline" size="sm" onClick={() => void saveAsFile()}>
            <Download className="size-3.5" />
            Save as file
          </Button>
        )}
      </div>
      {savedTo && (
        <Notice>
          <span>
            Saved to <span className="font-mono [overflow-wrap:anywhere]">{savedTo}</span>.
          </span>
        </Notice>
      )}
      {error && <Notice tone="warning">{error}</Notice>}
      <label className="flex cursor-pointer items-start gap-2.5 text-sm text-soft pointer-coarse:min-h-12">
        <input
          type="checkbox"
          checked={saved}
          onChange={(event) => setSaved(event.target.checked)}
          className="mt-0.5 accent-accent"
        />
        <span>I keep my recovery key where only I can reach it.</span>
      </label>
      <DialogFooter>
        <Button onClick={onDone} disabled={!saved}>
          Done
        </Button>
      </DialogFooter>
    </>
  );
}
