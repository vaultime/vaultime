// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { ArchiveRestore, FolderSync, GitMerge, Lock, Plus, Trash2 } from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useLibrary } from "@/features/library/library-context";
import { FolderRecoveryKeyDialog } from "@/features/settings/FolderRecoveryKeyDialog";
import { MergeDialog } from "@/features/settings/MergeDialog";
import {
  AddPcDialog,
  ChangeKeyDialog,
  DeletePlainDialog,
  RecoveryKeyOpenDialog,
  TypeCodeDialog,
} from "@/features/settings/OpenFolderDialogs";
import { keyringFirst } from "@/features/settings/keyring-first";
import { SlowStep } from "@/features/settings/SlowStep";
import { useStepCalls } from "@/features/settings/step-calls";
import { RestorePreview } from "@/features/settings/RestorePreview";
import { useSettings } from "@/features/settings/settings-context";
import { useSyncFolder } from "@/features/settings/sync-folder-context";
import { useFinishRestore } from "@/features/settings/use-finish-restore";
import { SYNC_AFTER_PLAY_KEEP, SYNC_BACKUP_KEEP, SYNC_FOLDER_STEP_POLL_MS } from "@/lib/constants";
import { backupHint } from "@/lib/merge";
import { ANY_DEVICE, DEVICE, openFileDialog } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import { formatLongDate } from "@/lib/time";
import type {
  AutoMerge,
  FolderKeyState,
  FolderPc,
  FolderStep,
  JoinOffer,
  LocalBackupSummary,
  MergePreview,
  NewRecoveryKey,
} from "@/lib/types";
import { coreErrorKind, describeError } from "@/lib/utils";
import { holdProtection } from "@/lib/window-protection";
import { numberWords } from "@/lib/words";

/** What the row of a PC in the sync folder says about it, `plain` when it writes plain backups into an encrypted folder. */
function pcHint(pc: FolderPc, waiting: AutoMerge | undefined, plain: boolean): string {
  if (pc.this_pc) {
    return `Backup of ${formatLongDate(pc.backup_created_at)}. Keeps the newest ${numberWords(SYNC_BACKUP_KEEP)} daily backups and the newest ${numberWords(SYNC_AFTER_PLAY_KEEP)} after play.`;
  }
  return plain ? `${backupHint(pc, waiting)} Not encrypted. Update Vaultime on it.` : backupHint(pc, waiting);
}

/** Whether the folder is encrypted, as far as this PC can tell. */
function isEncrypted(state: FolderKeyState | null): boolean {
  return state !== null && state.encryption !== "plain";
}

/**
 * What the section says of the sync folder's key, when not only that this
 * PC holds it. Nothing of a recovery key not kept while one `shows`.
 */
function keyNotice(state: FolderKeyState | null, shows: boolean): string | null {
  const wait = `Backups of this ${DEVICE} wait meanwhile.`;
  switch (state?.encryption) {
    case "plain":
      return "The backups in the sync folder are not encrypted yet. Anyone who can open the folder can read them.";
    case "locked":
      if (state.kept_key === "left_pick") {
        return `This folder holds the key file of a choice on this ${DEVICE} that stopped halfway, whose recovery key never showed, so nothing opens it. Vaultime removes it once it can, as when it starts.`;
      }
      if (state.kept_key === "emptied") {
        return `This ${DEVICE} kept the key of the sync folder, which holds no key file and nothing sealed now, and the system's credential store does not give that key. When the folder is on a drive or share that is away, connect it. Else choose it again with Change, which encrypts it anew.`;
      }
      if (state.key_damaged) {
        return `The key of the sync folder in the system's credential store is damaged. Open the folder again with a code from a ${ANY_DEVICE} that uses it, or with the folder's recovery key.`;
      }
      if (state.kept_key === "missing") {
        return `The system's credential store does not give the key of the sync folder, which this ${DEVICE} kept. Open the folder again with a code from a ${ANY_DEVICE} that uses it, or with the folder's recovery key.`;
      }
      return `Another ${ANY_DEVICE} encrypted the backups in this folder. Open it with a code from a ${ANY_DEVICE} that uses it, or with the folder's recovery key.`;
    case "keyring_locked":
      return "Vaultime reads the sync folder's key once the system's keyring is unlocked.";
    case "newer":
      return `A newer Vaultime encrypted the sync folder. Update Vaultime on this ${DEVICE}.`;
    case "behind":
      if (state.changed_here) {
        return `A key file in the sync folder says this ${DEVICE} changed the key, which it did not. Change the key here, then open the folder on your other ${ANY_DEVICE}s with a code from this one. ${wait}`;
      }
      if (state.key_file_missing) {
        return `Backups in the sync folder use a newer key, and its key file is not in the folder. If the sync service does not bring it, change the key on the ${ANY_DEVICE} that has the new key, then open the folder here with a code from it. ${wait}`;
      }
      if (state.unchecked.length > 0) {
        return `The sync folder holds a key file of a newer key this ${DEVICE} cannot check: ${state.unchecked.join(", ")}. Open the folder again with a code from a ${ANY_DEVICE} that has the new key, or with the new recovery key. If none of your ${ANY_DEVICE}s changed the key, delete that file from the folder's keys folder. ${wait}`;
      }
      return `The key of the sync folder changed on ${state.changed_by ?? `another ${ANY_DEVICE}`}. Open the folder again with a code from a ${ANY_DEVICE} that has the new key, or with the new recovery key. ${wait}`;
    default: {
      if (!state) return null;
      const said = [
        state.recovery_key === "unconfirmed" &&
          !shows &&
          "Vaultime closed before you said you keep the sync folder's new recovery key, which may not have shown at all. Change the key to get a new one.",
        state.key_file_gone &&
          `The key file of the sync folder is gone, so a new ${ANY_DEVICE} cannot open the folder with its recovery key. Change the key to write a new one.`,
        state.forged.length > 0 &&
          `Vaultime ignores ${state.forged.length === 1 ? "a key file" : "key files"} in the sync folder that no ${ANY_DEVICE} with the key wrote: ${state.forged.join(", ")}.`,
      ].filter(Boolean);
      return said.length > 0 ? said.join(" ") : null;
    }
  }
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

/** Ends the code shown once `offer` answered, so one that answers after its dialog closed ends too. */
function endCode(offer: Promise<JoinOffer> | null) {
  void (offer ?? Promise.resolve())
    .catch(() => {})
    .finally(() => void api.endSyncFolderCode().catch(() => {}));
}

/** The sync folder: where it is, the backups of this PC and the others in it, their merges and restores. */
export function SyncFolderSection() {
  const { sessions, refresh } = useLibrary();
  const { get } = useSettings();
  const finishRestore = useFinishRestore();
  const { waiting } = useSyncFolder();
  const autoBackup = get(SETTINGS.autoBackup);
  const [folder, setFolder] = useState<string | null>(null);
  const [keyState, setKeyState] = useState<FolderKeyState | null>(null);
  // A recovery key shown once, while the window stays out of shared screens.
  const [recoveryKey, setRecoveryKey] = useState<NewRecoveryKey | null>(null);
  // Why the window is not kept out of screenshots while the recovery key shows.
  const [exposed, setExposed] = useState<string | null>(null);
  // How the player opens a folder another PC encrypted.
  const [opening, setOpening] = useState<"recovery" | "code" | "add" | "change" | null>(null);
  const [replaced, setReplaced] = useState(false);
  const [deleting, setDeleting] = useState<FolderPc | null>(null);
  const [pcs, setPcs] = useState<FolderPc[]>([]);
  // Why the folder cannot be read now, said in place of its backups.
  const [problem, setProblem] = useState<string | null>(null);
  // What is being read or changed: the folder, or a PC's merge or restore.
  const [busy, setBusy] = useState<string | null>(null);
  // A step on the sync folder that still runs, as the core tells, also one
  // started before the section was shown again or left unanswered, and
  // what it waits for: the account's server or the folder.
  const [stepRuns, setStepRuns] = useState<FolderStep | null>(null);
  // The core steps the section and its dialogs wait for. One left
  // unanswered waits as its kind does until the core tells.
  const leftRunning = useCallback(
    (timed: boolean) => setStepRuns((runs) => runs ?? (timed ? "folder" : "account")),
    [],
  );
  const steps = useStepCalls(leftRunning);
  const track = <T,>(call: () => Promise<T>, timed = true) => steps.start(call, timed).done;
  const locked = busy !== null || stepRuns !== null || steps.running;
  // Merge and Restore are no steps, and the core says when a Delete meets
  // one, so the rows wait for every step but a try with the account.
  const rowsLocked = busy !== null || steps.timed || stepRuns === "folder";
  // What the core says the section's own call to the account waits for,
  // asked while one is in flight, so the slow notice times it only once it
  // waits for the folder.
  const [ownStep, setOwnStep] = useState<FolderStep | null>(null);
  // The offer of a code, started by the click that opens it, so a dialog
  // drawn twice never asks twice, and kept for the code's end.
  const [offered, setOffered] = useState<Promise<JoinOffer> | null>(null);
  const offering = useRef<Promise<JoinOffer> | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // A folder the core refused while an earlier pick that stopped halfway keeps its key.
  const [leftPick, setLeftPick] = useState<{ picked: string; message: string } | null>(null);
  const [pending, setPending] = useState<{ deviceId: string; preview: MergePreview } | null>(null);
  const [restoring, setRestoring] = useState<{ deviceId: string; summary: LocalBackupSummary } | null>(null);
  // Taking over the backup's PC is right when this PC is that one set up again.
  const [takeOver, setTakeOver] = useState(true);
  // The PCs whose previews are open, let go when Settings closes, and null
  // once it closed, as for a recovery key that comes after.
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

  // What the core says runs counts only while the section waits for none of
  // its own calls, as a read during its own try would take that try for one
  // started before and leave it.
  const stepsRead = useEffectEvent((runs: FolderStep | null) => {
    if (!steps.running) setStepRuns(runs);
  });
  // Read again whenever the sessions or the merges that wait change, as a
  // merge changes what is due and a newer backup that waits needs its row.
  useEffect(() => {
    let cancelled = false;
    const listed = api.listSyncFolderPcs().then(
      (found): [FolderPc[], string | null] => [found, null],
      (error: unknown): [FolderPc[], string | null] => [[], describeError(error)],
    );
    // A key that does not read leaves the folder and Stop in place.
    const keyed = api.syncFolderKeyState().then(
      (state): [FolderKeyState | null, string | null] => [state, null],
      (error: unknown): [FolderKeyState | null, string | null] => [null, describeError(error)],
    );
    Promise.all([api.getSyncFolder(), listed, keyed, api.syncFolderStepRuns()])
      .then(([nextFolder, [nextPcs, nextProblem], [nextKeyState, keyProblem], runs]) => {
        if (cancelled) return;
        stepsRead(runs);
        setFolder(nextFolder);
        setPcs(nextPcs);
        setProblem(nextProblem);
        setKeyState(nextKeyState);
        if (keyProblem) setError(keyProblem);
      })
      .catch((readError) => {
        if (!cancelled) setError(describeError(readError));
      });
    return () => {
      cancelled = true;
    };
  }, [sessions, waiting]);

  async function run(key: string, task: () => Promise<void>) {
    try {
      setBusy(key);
      setError(null);
      setMessage(null);
      await task();
    } catch (stepError) {
      setError(describeError(stepError));
    } finally {
      setBusy(null);
    }
  }

  const choose = () =>
    run("folder", async () => {
      const picked = await openFileDialog({ multiple: false, directory: true, title: "Choose the sync folder" });
      if (typeof picked === "string") await pick(picked);
    });

  // The player lets go of the earlier pick, whose files there stay unreadable, and chooses again.
  const letGoAndPick = () =>
    run("folder", async () => {
      if (!leftPick) return;
      setLeftPick(null);
      await keyringFirst(false);
      await track(() => api.letGoOfSyncFolderPick());
      await pick(leftPick.picked);
    });

  /** Makes `picked` the sync folder, unless an earlier pick that stopped halfway keeps its key. */
  async function pick(picked: string) {
    setLeftPick(null);
    await keyringFirst(false);
    const chosen = await track(() => api.setSyncFolder(picked)).catch((error: unknown) => {
      if (coreErrorKind(error) !== "pick_left") throw error;
      setLeftPick({ picked, message: describeError(error) });
      return null;
    });
    if (!chosen) return;
    setFolder(chosen.folder);
    setKeyState(null);
    if (chosen.recovery_key) await showRecoveryKey(chosen.recovery_key);
    const [found, nextKeyState] = await Promise.all([api.listSyncFolderPcs(), api.syncFolderKeyState()]);
    setPcs(found);
    setProblem(null);
    setKeyState(nextKeyState);
    if (nextKeyState && nextKeyState.encryption !== "plain" && nextKeyState.encryption !== "open") return;
    const encrypted = chosen.recovery_key
      ? `Your backups in this folder are encrypted with a key your ${ANY_DEVICE}s share. `
      : chosen.no_keyring
        ? `The system's credential store does not work on this ${DEVICE}, so Vaultime cannot keep a key there, and the backups in this folder are not encrypted. `
        : "";
    // A PC that played nothing yet copies nothing, so a new one can restore first.
    setMessage(
      encrypted +
        (found.some((pc) => pc.this_pc)
          ? `A backup of this ${DEVICE} is in the folder now. Choose the same folder on your other ${ANY_DEVICE}s.`
          : `Once you play, a backup of this ${DEVICE} goes into the folder. Choose the same folder on your other ${ANY_DEVICE}s.`),
    );
  }

  // Once a step the section did not start ends, what it left shows.
  const stepEnded = useEffectEvent(async () => {
    setStepRuns(null);
    setFolder(await api.getSyncFolder());
    await readAgain();
  });
  const stepLeft = stepRuns !== null;
  useEffect(() => {
    if (!stepLeft) return;
    const timer = setInterval(() => {
      api
        .syncFolderStepRuns()
        .then((runs) => (runs ? setStepRuns(runs) : stepEnded()))
        .catch((readError: unknown) => setError(describeError(readError)));
    }, SYNC_FOLDER_STEP_POLL_MS);
    return () => clearInterval(timer);
  }, [stepLeft]);
  useEffect(() => {
    if (!steps.untimed) return;
    let ended = false;
    const timer = setInterval(() => {
      api
        .syncFolderStepRuns()
        .then((runs) => {
          if (!ended) setOwnStep(runs);
        })
        .catch((readError: unknown) => setError(describeError(readError)));
    }, SYNC_FOLDER_STEP_POLL_MS);
    return () => {
      ended = true;
      clearInterval(timer);
      setOwnStep(null);
    };
  }, [steps.untimed]);
  // A code offered goes with the section.
  useEffect(() => () => endCode(offering.current), []);

  // A PC signed in to the account takes a key it lacks from there.
  const openedByAccount = useEffectEvent(async () => {
    await readAgain();
    setMessage("Opened with your cloud account.");
  });
  // A try that took nothing or met a step that runs reads again, as that
  // step may bring the key, and waits for it to end.
  const triedInVain = useEffectEvent(async () => {
    try {
      await readStepsAgain();
    } catch (readError) {
      setError(describeError(readError));
    }
  });
  const lacksKey = folder !== null && (keyState?.encryption === "locked" || keyState?.encryption === "behind");
  // Tried without the keyring asking, so opening Settings never has it ask.
  // One that would ask waits for the player's click on Unlock. It is a step
  // in the core, so it waits for one that runs, and one left unanswered
  // counts as running until the core says it ended.
  const [accountLocked, setAccountLocked] = useState(false);
  const startStep = steps.start;
  useEffect(() => {
    if (!lacksKey || stepRuns) return;
    let cancelled = false;
    // It waits for the account's server, which the slow notice does not time.
    const tried = startStep(() => api.openSyncFolderWithAccount(false), false);
    tried.done.then(
      (opened) => {
        if (cancelled) return;
        setAccountLocked(false);
        return opened ? openedByAccount() : triedInVain();
      },
      (error: unknown) => {
        if (cancelled) return;
        const keyringLocked = coreErrorKind(error) === "locked";
        setAccountLocked(keyringLocked);
        if (!keyringLocked) return triedInVain();
      },
    );
    return () => {
      cancelled = true;
      tried.leave();
    };
  }, [lacksKey, folder, stepRuns, startStep]);
  const shownKey: FolderKeyState | null =
    accountLocked && lacksKey && keyState ? { ...keyState, encryption: "keyring_locked" } : keyState;
  const keyText =
    accountLocked && lacksKey
      ? "Vaultime opens the sync folder with your cloud account once the system's keyring is unlocked."
      : keyNotice(shownKey, recoveryKey !== null);

  /**
   * Shows a new recovery key once, with the window out of shared screens
   * first, or hidden until the player shows it anyway. A section that
   * closed meanwhile lets go of the hold at once.
   */
  async function showRecoveryKey(key: NewRecoveryKey, changed = false) {
    const reason = await holdProtection("the key");
    if (!open.current) return void api.protectWindow(false).catch(() => {});
    setExposed(reason);
    setReplaced(changed);
    setRecoveryKey(key);
  }

  // The hold a recovery key took goes once it closes, also with the section.
  useEffect(() => {
    if (recoveryKey === null) return;
    return () => void api.protectWindow(false).catch(() => {});
  }, [recoveryKey]);

  /**
   * Closes the recovery key once the player keeps it, which the section notes
   * for that key, so it offers no new one.
   */
  function dismissRecoveryKey() {
    if (recoveryKey === null) return;
    setRecoveryKey(null);
    api
      .confirmSyncFolderRecoveryKey(recoveryKey.check)
      .then(readAgain)
      .catch((confirmError: unknown) => setError(describeError(confirmError)));
  }

  const encrypt = () =>
    run("folder", async () => {
      await keyringFirst();
      const key = await track(() => api.encryptSyncFolder());
      await showRecoveryKey(key);
      await readAgain();
      setMessage(
        `The folder is encrypted. Update Vaultime on your other ${ANY_DEVICE}s and open the folder there with a code from this one.`,
      );
    });

  const changed = (key: NewRecoveryKey) =>
    run("folder", async () => {
      setOpening(null);
      await showRecoveryKey(key, true);
      await readAgain();
      setMessage(`The key changed. Open the folder on your other ${ANY_DEVICE}s with a code from this one.`);
    });

  /** Reads the PCs and the key again, once this PC holds the key. */
  async function readAgain() {
    const [found, nextKeyState] = await Promise.all([api.listSyncFolderPcs(), api.syncFolderKeyState()]);
    setPcs(found);
    setKeyState(nextKeyState);
  }

  /** `readAgain` with the steps that run, which the section then waits for. */
  async function readStepsAgain() {
    const [runs] = await Promise.all([api.syncFolderStepRuns(), readAgain()]);
    setStepRuns(runs);
  }

  const unlock = () =>
    run("folder", async () => {
      if (accountLocked) {
        setAccountLocked(false);
        try {
          // The keyring asks first, so the step counts only once it answered.
          await api.cloudAccount(true);
          const byAccount = await track(() => api.openSyncFolderWithAccount(true), false);
          await readAgain();
          if (byAccount) setMessage("Opened with your cloud account.");
        } catch (error) {
          // A prompt the player dismissed keeps Unlock, any other failure
          // reads what holds now.
          if (coreErrorKind(error) === "locked") setAccountLocked(true);
          else await readStepsAgain().catch(() => {});
          throw error;
        }
        return;
      }
      await api.unlockSyncFolderKey();
      await readAgain();
    });

  const opened = () =>
    run("folder", async () => {
      setOpening(null);
      await readAgain();
      setMessage("The folder is open.");
    });

  async function closeRestore() {
    if (!restoring) return;
    setRestoring(null);
    await letGo(restoring.deviceId, setError);
  }

  function addPc() {
    const offer = keyringFirst().then(() => track(() => api.offerSyncFolderCode()));
    // Its dialog says why it failed.
    offer.catch(() => {});
    offering.current = offer;
    setOffered(offer);
    setOpening("add");
  }

  function closeAddPc() {
    setOpening(null);
    setOffered(null);
    endCode(offering.current);
    offering.current = null;
  }

  const stop = () =>
    run("folder", async () => {
      await closeRestore();
      await keyringFirst(false);
      await track(() => api.setSyncFolder(null));
      setFolder(null);
      setKeyState(null);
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
          <Button variant="outline" size="sm" onClick={choose} disabled={locked}>
            <FolderSync className="size-3.5" />
            {folder ? "Change" : "Choose"}
          </Button>
          {folder && (
            <Button variant="ghost" size="sm" onClick={stop} disabled={locked}>
              Stop
            </Button>
          )}
        </span>
      </PageRow>
      {stepRuns === "account" || (steps.untimed && ownStep !== "folder") ? (
        <p className="mt-2 text-meta text-soft">Asking your cloud account for the folder's key…</p>
      ) : (
        stepRuns === "folder" &&
        busy === null && <p className="mt-2 text-meta text-soft">A step on the sync folder is still running.</p>
      )}
      <SlowStep
        running={steps.timed || stepRuns === "folder" || (steps.untimed && ownStep === "folder")}
        className="mt-4"
      />
      {leftPick && (
        <Notice tone="warning" className="mt-4 [overflow-wrap:anywhere]">
          <span>{leftPick.message}</span>
          <Button variant="outline" size="sm" className="mt-3" onClick={() => void letGoAndPick()} disabled={locked}>
            Let it go and choose
          </Button>
        </Notice>
      )}
      {folder && keyState?.encryption === "open" && (
        <PageRow label="Key" hint={`Encrypted. Your ${ANY_DEVICE}s share the key.`}>
          <span className="flex flex-wrap gap-2">
            <Button variant="outline" size="sm" onClick={addPc} disabled={locked}>
              <Plus className="size-3.5" />
              Add a {ANY_DEVICE}
            </Button>
            <Button variant="ghost" size="sm" onClick={() => setOpening("change")} disabled={locked}>
              Change the key
            </Button>
          </span>
        </PageRow>
      )}
      {folder && keyState?.encryption === "open" && keyState.account_refused && (
        <Notice tone="warning" className="mt-4">
          {keyState.account_refused}
        </Notice>
      )}
      {folder && keyState?.encryption === "open" && keyState.unread > 0 && (
        <Notice tone="warning" className="mt-4">
          <span>
            {keyState.unread === 1
              ? `The backups of a ${ANY_DEVICE} in the folder use a key this ${DEVICE} lacks, as the key changed on two at once.`
              : `The backups of ${numberWords(keyState.unread)} ${ANY_DEVICE}s in the folder use a key this ${DEVICE} lacks, as the key changed on two at once.`}{" "}
            Type a code from the {ANY_DEVICE} whose key the others should share.
          </span>
          <Button variant="outline" size="sm" className="mt-3" onClick={() => setOpening("code")} disabled={locked}>
            Type a code
          </Button>
        </Notice>
      )}
      {folder && keyText && (
        <Notice tone="warning" className="mt-4">
          <span>{keyText}</span>
          {shownKey?.encryption === "plain" && (
            <Button variant="outline" size="sm" className="mt-3" onClick={() => void encrypt()} disabled={locked}>
              <Lock className="size-3.5" />
              Encrypt
            </Button>
          )}
          {shownKey?.encryption === "keyring_locked" && (
            <Button variant="outline" size="sm" className="mt-3" onClick={() => void unlock()} disabled={locked}>
              Unlock
            </Button>
          )}
          {shownKey?.encryption === "open" && shownKey.recovery_key === "unconfirmed" && recoveryKey === null && (
            <Button variant="outline" size="sm" className="mt-3" onClick={() => setOpening("change")} disabled={locked}>
              Change the key
            </Button>
          )}
          {shownKey?.encryption === "behind" && shownKey.changed_here && (
            <Button variant="outline" size="sm" className="mt-3" onClick={() => setOpening("change")} disabled={locked}>
              Change the key
            </Button>
          )}
          {((shownKey?.encryption === "locked" && shownKey.kept_key !== "left_pick") ||
            (shownKey?.encryption === "behind" && !shownKey.changed_here)) && (
            <span className="mt-3 flex flex-wrap gap-2">
              <Button variant="outline" size="sm" onClick={() => setOpening("code")} disabled={locked}>
                Type a code
              </Button>
              <Button variant="ghost" size="sm" onClick={() => setOpening("recovery")} disabled={locked}>
                Use the recovery key
              </Button>
            </span>
          )}
        </Notice>
      )}
      {folder && !autoBackup && (
        <Notice tone="warning" className="mt-4">
          Automatic backups are off, so no new backup of this {DEVICE} reaches the folder by itself, only when you
          choose, encrypt or open the folder or change its key here.
        </Notice>
      )}
      {pcs.map((pc) => {
        // Merged by hand since the last check, it waits no more.
        const waits = pc.newer
          ? waiting.find((merge) => merge.device_id === pc.device_id && merge.backup_id === pc.backup_id)
          : undefined;
        // Read with the buttons, which repeat on every row.
        const name = <span className="sr-only"> {pc.name ?? (pc.this_pc ? `this ${DEVICE}` : `another ${ANY_DEVICE}`)}</span>;
        const plain = !pc.this_pc && pc.storage === "plain" && isEncrypted(keyState);
        return (
          <PageRow
            key={pc.device_id}
            label={pc.this_pc ? `${pc.name ?? `This ${DEVICE}`}, this ${DEVICE}` : (pc.name ?? `Another ${ANY_DEVICE}`)}
            hint={pcHint(pc, waits, plain)}
          >
            <span className="flex gap-2">
              {!pc.this_pc && (!pc.merged_before || waits) && (
                <Button variant="outline" size="sm" disabled={rowsLocked} onClick={() => void merge(pc)}>
                  <GitMerge className="size-3.5" />
                  {busy === `merge:${pc.device_id}` ? "Reading…" : "Merge"}
                  {name}
                </Button>
              )}
              <Button variant="ghost" size="sm" disabled={rowsLocked} onClick={() => void inspect(pc)}>
                <ArchiveRestore className="size-3.5" />
                {busy === `restore:${pc.device_id}` ? "Reading…" : "Restore"}
                {name}
              </Button>
              {plain && (
                <Button variant="ghost" size="sm" disabled={rowsLocked} onClick={() => setDeleting(pc)}>
                  <Trash2 className="size-3.5" />
                  Delete
                  {name}
                </Button>
              )}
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
      {error && (
        <Notice tone="warning" className="mt-5">
          {error}
        </Notice>
      )}
      <FolderRecoveryKeyDialog
        recoveryKey={recoveryKey?.key ?? null}
        replaced={replaced}
        exposed={exposed}
        onDone={dismissRecoveryKey}
      />
      <RecoveryKeyOpenDialog
        open={opening === "recovery"}
        steps={steps.start}
        onOpenChange={(open) => setOpening(open ? "recovery" : null)}
        onOpened={() => void opened()}
      />
      <TypeCodeDialog
        open={opening === "code"}
        steps={steps.start}
        onOpenChange={(open) => setOpening(open ? "code" : null)}
        onOpened={() => void opened()}
      />
      <AddPcDialog
        open={opening === "add"}
        offered={offered}
        steps={steps.start}
        onNewCode={addPc}
        onOpenChange={(open) => (open ? undefined : closeAddPc())}
      />
      <DeletePlainDialog
        pc={deleting}
        steps={steps.start}
        onOpenChange={(open) => {
          if (!open) setDeleting(null);
        }}
        onDeleted={() => {
          setDeleting(null);
          setMessage("The plain backups went from the folder.");
          refresh().catch(() => {});
        }}
      />
      <ChangeKeyDialog
        open={opening === "change"}
        steps={steps.start}
        onOpenChange={(open) => setOpening(open ? "change" : null)}
        onChanged={(key) => void changed(key)}
      />
      {restoring && (
        <RestorePreview
          id="sync-take-over"
          summary={restoring.summary}
          takeOver={takeOver}
          busy={rowsLocked}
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
            void letGo(pending.deviceId, setError);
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
