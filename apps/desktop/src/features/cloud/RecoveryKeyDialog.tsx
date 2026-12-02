// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Check, Copy, Download } from "lucide-react";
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
import { CAN, PHONE, saveFileDialog } from "@/lib/platform";
import { cloudSaveRecoveryKey, protectWindow } from "@/lib/tauri";
import { describeError } from "@/lib/utils";
import { useCloudSession } from "./cloud-context";

/** The name the save dialog offers for the recovery key. */
const RECOVERY_KEY_FILE = "Vaultime recovery key.txt";

/**
 * A new recovery key, shown this once. It closes only once the player says
 * they saved it, as no one can show it again.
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
            onDone={dismissRecoveryKey}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

function RecoveryKeyContent({
  recoveryKey,
  replaced,
  onDone,
}: {
  recoveryKey: string;
  replaced: boolean;
  onDone: () => void;
}) {
  const [saved, setSaved] = useState(false);
  const [copied, setCopied] = useState(false);
  const [savedTo, setSavedTo] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // The key sets a new password on its own, so it stays off shared screens.
  useEffect(() => {
    if (PHONE) return;
    void protectWindow(true).catch(() => {});
    return () => void protectWindow(false).catch(() => {});
  }, []);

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
      const path = await saveFileDialog({
        defaultPath: RECOVERY_KEY_FILE,
        filters: [{ name: "Text", extensions: ["txt"] }],
      });
      if (!path) return;
      setSavedTo(await cloudSaveRecoveryKey(path, recoveryKey));
    } catch (saveError) {
      setError(describeError(saveError));
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Your recovery key</DialogTitle>
        <DialogDescription>
          It sets a new password if you forget yours. Without the password, this key or a device signed in to
          the account nobody can open your backups, whoever runs the server included. Vaultime shows it only this
          once.
          {replaced && " Your earlier recovery key no longer works."}
        </DialogDescription>
      </DialogHeader>
      <p
        className="rounded-lg border border-hairline bg-ink/40 px-4 py-3 text-center font-mono text-base tracking-wide select-all"
        aria-label="Recovery key"
      >
        {recoveryKey}
      </p>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" onClick={() => void copy()}>
          {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
          {copied ? "Copied" : "Copy"}
        </Button>
        {CAN.useFiles && (
          <Button variant="outline" size="sm" onClick={() => void saveAsFile()}>
            <Download className="size-3.5" />
            Save as file
          </Button>
        )}
      </div>
      {savedTo && <Notice>Saved to {savedTo}.</Notice>}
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
