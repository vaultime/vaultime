// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { RestorePreview } from "@/features/settings/RestorePreview";
import { useFinishRestore } from "@/features/settings/use-finish-restore";
import { DEVICE_NAME_MAX_CHARS, LEDGER_KEY_CHANGED_EVENT } from "@/lib/constants";
import { ledgerSentence } from "@/lib/sentences";
import * as api from "@/lib/tauri";
import { formatCalendarDay } from "@/lib/time";
import type { LedgerKeyState, LocalBackupSummary, ThisPc } from "@/lib/types";
import { cn, describeError, logFailure } from "@/lib/utils";
import { ANY_DEVICE, DEVICE, listen } from "@/lib/platform";

/** Where the key of this device's ledger stands, in a sentence, none while all is well. */
function keySentence(state: LedgerKeyState): string | null {
  switch (state) {
    case "waiting":
      return `This ${DEVICE}'s credential store is locked, so its ledger signs the play recorded since once it opens. Until then nothing goes to your other devices or the cloud.`;
    case "unkept":
      return `The credential store did not take this ${DEVICE}'s new key yet, so its play stays here until it does.`;
    case "in_file":
      return `No credential store answered, so this ${DEVICE} keeps its key in a file next to its data until one does.`;
    case "ready":
      return null;
  }
}

/** The name of this PC and what its ledger vouches for. */
export function ThisPcSection() {
  const [pc, setPc] = useState<ThisPc | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  // Offered once Unlock did not open the store, for a store that lost the key or no longer opens.
  const [stillLocked, setStillLocked] = useState(false);
  // The backup of the copied data folder, about to be restored to continue as the PC it came from.
  const [copyPreview, setCopyPreview] = useState<LocalBackupSummary | null>(null);
  const [takeOver, setTakeOver] = useState(true);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { account, describeDevice } = useCloudSession();
  const finishRestore = useFinishRestore();

  useEffect(() => {
    let cancelled = false;
    const load = () =>
      api
        .getThisPc()
        .then((next) => {
          if (cancelled) return;
          setPc(next);
          setName((typed) => typed || next.name);
        })
        .catch((loadError) => {
          if (!cancelled) setError(describeError(loadError));
        });
    void load();
    // The key may read by itself, as when another program unlocked the store.
    const stop = listen(LEDGER_KEY_CHANGED_EVENT, () => void load());
    return () => {
      cancelled = true;
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);

  async function readKey(step: () => Promise<ThisPc>) {
    setBusy(true);
    setError(null);
    try {
      const next = await step();
      setPc(next);
      setStillLocked(next.key === "waiting");
    } catch (keyError) {
      setStillLocked(true);
      setError(describeError(keyError));
    } finally {
      setBusy(false);
    }
  }

  async function run(task: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await task();
    } catch (taskError) {
      setError(describeError(taskError));
    } finally {
      setBusy(false);
    }
  }

  const previewCopy = (path: string) =>
    run(async () => {
      setMessage(null);
      setTakeOver(true);
      setCopyPreview(await api.inspectLocalBackup(path));
    });

  const continueAsCopy = () =>
    run(async () => {
      if (!copyPreview) return;
      // Only a takeover the preview offered, as in the other restores.
      const offered = Boolean(copyPreview.continues_as);
      const summary = await api.importLocalBackup(copyPreview.backup_path, takeOver && offered);
      setCopyPreview(null);
      setMessage(await finishRestore("Backup", summary));
      setPc(await api.getThisPc());
    });

  async function saveName() {
    if (!pc) return;
    if (name.trim() === "" || name.trim() === pc.name) {
      setName(pc.name);
      return;
    }
    setError(null);
    try {
      const next = await api.renameThisPc(name);
      setPc(next);
      setName(next.name);
      // The cloud server keeps the name sealed, so it gets the new one.
      if (account) describeDevice().catch(logFailure("sending this PC's new name to the cloud server"));
    } catch (renameError) {
      setError(describeError(renameError));
    }
  }

  const title = `This ${DEVICE}`;
  const description = "Helps you notice sessions changed or removed outside Vaultime.";
  const errorNotice = error && (
    <Notice tone="warning" className={cn(pc && "mt-5")}>
      {error}
    </Notice>
  );
  // A PC that could not be read says why in place of its rows.
  if (!pc) {
    return error === null ? null : (
      <PageSection title={title} description={description}>
        {errorNotice}
      </PageSection>
    );
  }
  const sound = !pc.ledger.broken && pc.ledger.missing_sessions === 0;
  const keyHint = keySentence(pc.key);
  const copyBackup = pc.copy_backup;
  return (
    <PageSection title={title} description={description}>
      <PageRow label="Name" htmlFor="pc-name" hint={`How this ${DEVICE} shows up on your other ${ANY_DEVICE}s.`} field>
        <Input
          id="pc-name"
          className="w-56 @max-[28em]:w-full"
          value={name}
          maxLength={DEVICE_NAME_MAX_CHARS}
          onChange={(event) => setName(event.target.value)}
          onBlur={() => void saveName()}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
      </PageRow>
      <PageRow
        label="Ledger"
        hint={`${ledgerSentence(pc.ledger)}${pc.ledger.began_at ? ` Kept since ${formatCalendarDay(pc.ledger.began_at)}.` : ""}`}
      >
        <span className="flex items-center gap-2">
          <span className={sound ? "size-2 rounded-full bg-accent" : "size-2 rounded-full bg-amber"} />
          <span className="text-soft">{pc.ledger.broken ? "Changed" : sound ? "In order" : "Sessions missing"}</span>
        </span>
      </PageRow>
      {pc.copied_from && (
        <PageRow
          label="Started from a copy"
          hint={`This ${DEVICE} started from a copy of ${pc.copied_from}'s data folder and goes on as a ${DEVICE} of its own. ${pc.copied_from}'s play stays ${pc.copied_from}'s.${copyBackup ? ` Until it holds play or changes of its own, it can continue as ${pc.copied_from} instead, as when you moved to this ${DEVICE}.` : ""}`}
        >
          {copyBackup && (
            <Button variant="outline" size="sm" disabled={busy} onClick={() => void previewCopy(copyBackup)}>
              Continue as {pc.copied_from}
            </Button>
          )}
        </PageRow>
      )}
      {copyPreview && (
        <RestorePreview
          id="copy-take-over"
          summary={copyPreview}
          takeOver={takeOver}
          busy={busy}
          onTakeOverChange={setTakeOver}
          onRestore={() => void continueAsCopy()}
          onCancel={() => setCopyPreview(null)}
        />
      )}
      {message && <Notice className="mt-5">{message}</Notice>}
      {errorNotice}
      {keyHint && (
        <PageRow
          label="Key"
          hint={
            stillLocked
              ? `${keyHint} If the store lost the key or no longer opens, sign with a new key. Your other devices then ask you once to confirm it.`
              : keyHint
          }
        >
          {(pc.key === "waiting" || pc.key === "unkept") && (
            <span className="flex flex-wrap justify-end gap-2">
              <Button variant="outline" size="sm" disabled={busy} onClick={() => void readKey(api.unlockLedgerKey)}>
                Unlock
              </Button>
              {stillLocked && pc.key === "waiting" && (
                <Button variant="outline" size="sm" disabled={busy} onClick={() => void readKey(api.signWithNewKey)}>
                  Sign with a new key
                </Button>
              )}
            </span>
          )}
        </PageRow>
      )}
    </PageSection>
  );
}
