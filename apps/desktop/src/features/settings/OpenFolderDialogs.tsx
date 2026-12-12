// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type FormEvent, useEffect, useEffectEvent, useState } from "react";
import { KeyRound, Link2, Loader2, RefreshCw, Trash2 } from "lucide-react";
import { HiddenSecret } from "@/components/layout/HiddenSecret";
import { Notice } from "@/components/layout/Page";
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
import { SYNC_JOIN_CODE_MINUTES, SYNC_JOIN_POLL_MS } from "@/lib/constants";
import { ANY_DEVICE } from "@/lib/platform";
import {
  changeSyncFolderKey,
  cloudAccount,
  cloudDevices,
  deleteSyncFolderPlainBackups,
  letInSyncFolderPc,
  lookAtSyncFolderCode,
  openSyncFolderWithRecoveryKey,
  protectWindow,
  stopWaitingForSyncFolderKey,
  takeSyncFolderCode,
  waitForSyncFolderKey,
} from "@/lib/tauri";
import type { JoinOffer, JoinStep, NewRecoveryKey } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { holdProtection } from "@/lib/window-protection";
import { SlowStep } from "@/features/settings/SlowStep";
import { keyringFirst } from "@/features/settings/keyring-first";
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
      await keyringFirst();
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

/**
 * Changes the key of the sync folder, for a PC the player no longer uses
 * that still has it, or a recovery key that got out. The new recovery key
 * shows next.
 */
export function ChangeKeyDialog({
  open,
  steps,
  onOpenChange,
  onChanged,
}: {
  open: boolean;
  /** The section's count of the core steps it waits for. */
  steps: StartStep;
  onOpenChange: (open: boolean) => void;
  onChanged: (recoveryKey: NewRecoveryKey) => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>{open && <ChangeKey steps={steps} onChanged={onChanged} />}</DialogContent>
    </Dialog>
  );
}

function ChangeKey({ steps, onChanged }: { steps: StartStep; onChanged: (recoveryKey: NewRecoveryKey) => void }) {
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const track = useOwnSteps(steps);
  // Signed in, the account's other devices take the new key by themselves.
  const [account, setAccount] = useState<{ username: string; others: string[] } | null>(null);
  const [share, setShare] = useState(true);

  useEffect(() => {
    let cancelled = false;
    cloudAccount()
      .then(async (signedIn) => {
        if (!signedIn) return;
        const devices = await cloudDevices().catch(() => []);
        const others = devices.filter((device) => !device.this_device).map((device) => device.device_name);
        if (!cancelled) setAccount({ username: signedIn.username, others });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  async function change() {
    setBusy(true);
    setProblem(null);
    try {
      await keyringFirst();
      onChanged(await track(() => changeSyncFolderKey(share)));
    } catch (error) {
      setProblem(describeError(error));
      setBusy(false);
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Change the key</DialogTitle>
        <DialogDescription>
          Do this when a {ANY_DEVICE} you no longer use still has the key, or the recovery key got out. You get a new
          recovery key, and the old one stops working for new backups. Your other {ANY_DEVICE}s open the folder again
          with a code from this one.
        </DialogDescription>
      </DialogHeader>
      {account && (
        <label className="flex cursor-pointer items-start gap-2.5 text-sm text-soft pointer-coarse:min-h-12">
          <input
            type="checkbox"
            checked={share}
            onChange={(event) => setShare(event.target.checked)}
            className="mt-0.5 accent-accent"
          />
          <span>
            {ANY_DEVICE}s signed in to {account.username} take the new key by themselves
            {account.others.length > 0 && `: ${account.others.join(", ")}`}. Remove one you no longer use under Cloud
            first.
          </span>
        </label>
      )}
      {problem && <Notice tone="warning">{problem}</Notice>}
      <SlowStep running={busy} />
      <DialogFooter>
        <DialogClose render={<Button type="button" variant="ghost" />}>Cancel</DialogClose>
        <Button onClick={() => void change()} disabled={busy}>
          <RefreshCw className="size-4" />
          {busy ? "Changing…" : "Change the key"}
        </Button>
      </DialogFooter>
    </>
  );
}

/**
 * Deletes the plain backups of another PC from the encrypted sync folder,
 * for a PC that is gone, whose plain history would stay readable for good.
 */
export function DeletePlainDialog({
  pc,
  steps,
  onOpenChange,
  onDeleted,
}: {
  pc: { device_id: string; name: string | null } | null;
  /** The section's count of the core steps it waits for. */
  steps: StartStep;
  onOpenChange: (open: boolean) => void;
  onDeleted: () => void;
}) {
  return (
    <Dialog open={pc !== null} onOpenChange={onOpenChange}>
      <DialogContent>{pc && <DeletePlain pc={pc} steps={steps} onDeleted={onDeleted} />}</DialogContent>
    </Dialog>
  );
}

function DeletePlain({
  pc,
  steps,
  onDeleted,
}: {
  pc: { device_id: string; name: string | null };
  steps: StartStep;
  onDeleted: () => void;
}) {
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const track = useOwnSteps(steps);

  async function remove() {
    setBusy(true);
    setProblem(null);
    try {
      await track(() => deleteSyncFolderPlainBackups(pc.device_id));
      onDeleted();
    } catch (error) {
      setProblem(describeError(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Delete these backups?</DialogTitle>
        <DialogDescription>
          The backups of {pc.name ?? `that ${ANY_DEVICE}`} in the sync folder are not encrypted. They go from the folder
          for every {ANY_DEVICE} that uses it. Do this for a {ANY_DEVICE} you no longer use. Your sync service may keep
          them in its version history for a while.
        </DialogDescription>
      </DialogHeader>
      {problem && <Notice tone="warning">{problem}</Notice>}
      <SlowStep running={busy} />
      <DialogFooter>
        <DialogClose render={<Button type="button" variant="ghost" />}>Cancel</DialogClose>
        <Button variant="destructive" onClick={() => void remove()} disabled={busy}>
          <Trash2 className="size-4" />
          {busy ? "Deleting…" : "Delete backups"}
        </Button>
      </DialogFooter>
    </>
  );
}

/** Looks every `SYNC_JOIN_POLL_MS` with `look` until it says to stop, while mounted. */
function usePolling(look: () => Promise<boolean>, active: boolean) {
  const looking = useEffectEvent(look);
  useEffect(() => {
    if (!active) return;
    let stopped = false;
    let timer = 0;
    const poll = async () => {
      const goOn = await looking().catch(() => true);
      if (!stopped && goOn) timer = window.setTimeout(() => void poll(), SYNC_JOIN_POLL_MS);
    };
    timer = window.setTimeout(() => void poll(), SYNC_JOIN_POLL_MS);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [active]);
}

/**
 * Shows a code that lets one more PC into the sync folder, and asks the
 * player before the PC that typed it gets the key. The window stays out of
 * shared screens while the code shows, or the code stays hidden until the
 * player shows it anyway.
 */
export function AddPcDialog({
  open,
  offered,
  steps,
  onNewCode,
  onOpenChange,
}: {
  open: boolean;
  /** The offer of the code, started by the click that opened the dialog or by Show a new code. */
  offered: Promise<JoinOffer> | null;
  /** The section's count of the core steps it waits for. */
  steps: StartStep;
  /** Offers a new code in place of one that ended. */
  onNewCode: () => void;
  onOpenChange: (open: boolean) => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        {open && offered && <AddPc offered={offered} steps={steps} onNewCode={onNewCode} />}
      </DialogContent>
    </Dialog>
  );
}

function AddPc({
  offered,
  steps,
  onNewCode,
}: {
  offered: Promise<JoinOffer>;
  steps: StartStep;
  onNewCode: () => void;
}) {
  const [offer, setOffer] = useState<JoinOffer | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Why the window is not kept out of screenshots, undefined until the hold
  // answers, and whether the player shows the code anyway.
  const [exposed, setExposed] = useState<string | null>();
  const [shownAnyway, setShownAnyway] = useState(false);
  const track = useOwnSteps(steps);

  function show() {
    setError(null);
    setShownAnyway(false);
    onNewCode();
  }
  useEffect(() => {
    let mounted = true;
    void holdProtection("the code").then((reason) => {
      if (mounted) setExposed(reason);
    });
    return () => {
      mounted = false;
      void protectWindow(false).catch(() => {});
    };
  }, []);
  // The code ends where the dialog closes, see `SyncFolderSection`.
  useEffect(() => {
    let mounted = true;
    offered.then(
      (next) => {
        if (mounted) setOffer(next);
      },
      (offerError: unknown) => {
        if (mounted) setError(describeError(offerError));
      },
    );
    return () => {
      mounted = false;
    };
  }, [offered]);

  const step = offer?.step.step;
  usePolling(async () => {
    const next = await lookAtSyncFolderCode();
    setOffer(next);
    return next !== null && next.step.step !== "done" && next.step.step !== "ended";
  }, step === "waiting" || step === "asking" || step === "answered");

  async function letIn() {
    setError(null);
    setBusy(true);
    try {
      await keyringFirst();
      setOffer(await track(() => letInSyncFolderPc()));
    } catch (letError) {
      setError(describeError(letError));
    } finally {
      setBusy(false);
    }
  }

  const ended = offer?.step.step === "ended" ? offer.step.message : null;
  return (
    <>
      <DialogHeader>
        <DialogTitle>Add a {ANY_DEVICE}</DialogTitle>
        <DialogDescription>
          Type this code on the other {ANY_DEVICE} under Settings, Sync folder. It works for one {ANY_DEVICE} and for{" "}
          {SYNC_JOIN_CODE_MINUTES} minutes. Keep Vaultime open on both.
        </DialogDescription>
      </DialogHeader>
      {offer &&
        !ended &&
        step !== "done" &&
        exposed !== undefined &&
        (exposed && !shownAnyway ? (
          <HiddenSecret reason={exposed} onShow={() => setShownAnyway(true)} />
        ) : (
          <div>
            <span className="sr-only">Code</span>
            <p
              data-layout-whole
              className="rounded-lg border border-hairline bg-ink/40 px-4 py-3 text-center font-mono text-base tracking-wide select-all"
            >
              {offer.code}
            </p>
          </div>
        ))}
      {step === "waiting" && (
        <p className="flex items-center gap-2 text-sm text-soft">
          <Loader2 className="size-4 animate-spin" aria-hidden />
          Waiting for the other {ANY_DEVICE}. Its sync service may take a minute.
        </p>
      )}
      {step === "asking" && <Notice>A {ANY_DEVICE} typed the code. Let it in?</Notice>}
      {step === "answered" && <Notice>Waiting for the other {ANY_DEVICE} to take the key.</Notice>}
      {step === "done" && <Notice>The {ANY_DEVICE} can open the folder now.</Notice>}
      {(ended ?? error) && <Notice tone="warning">{ended ?? error}</Notice>}
      <SlowStep running={busy} />
      <DialogFooter>
        <DialogClose render={<Button variant="ghost" />}>{step === "done" ? "Done" : "Cancel"}</DialogClose>
        {step === "asking" && (
          <Button onClick={() => void letIn()} disabled={busy}>
            Let it in
          </Button>
        )}
        {(ended ?? error) && (
          <Button variant="outline" onClick={show}>
            <RefreshCw className="size-4" />
            Show a new code
          </Button>
        )}
      </DialogFooter>
    </>
  );
}

/**
 * Takes the code a PC that holds the folder's key shows, and waits for its
 * answer through the folder, which brings the key.
 */
export function TypeCodeDialog({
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
      <DialogContent>{open && <TypeCode steps={steps} onOpened={onOpened} />}</DialogContent>
    </Dialog>
  );
}

function TypeCode({ steps, onOpened }: { steps: StartStep; onOpened: () => void }) {
  const [typed, setTyped] = useState("");
  const [step, setStep] = useState<JoinStep | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  // Why the key that came could not be kept, as a store that refused it, which Try again asks once more.
  const [refused, setRefused] = useState<string | null>(null);
  const track = useOwnSteps(steps);
  useEffect(() => () => void stopWaitingForSyncFolderKey().catch(() => {}), []);

  usePolling(async () => {
    try {
      const next = await track(() => waitForSyncFolderKey());
      setStep(next);
      if (next.step === "done") onOpened();
      return next.step === "waiting";
    } catch (error) {
      setRefused(describeError(error));
      return false;
    }
  }, step?.step === "waiting" && refused === null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setProblem(null);
    try {
      await keyringFirst();
      setStep(await track(() => takeSyncFolderCode(typed)));
    } catch (error) {
      setProblem(describeError(error));
    }
  }

  if (step?.step === "waiting" || step?.step === "ended") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>Type a code</DialogTitle>
          <DialogDescription>The other {ANY_DEVICE} lets this one in.</DialogDescription>
        </DialogHeader>
        {refused ? (
          <Notice tone="warning">{refused}</Notice>
        ) : step.step === "waiting" ? (
          <p className="flex items-center gap-2 text-sm text-soft">
            <Loader2 className="size-4 animate-spin" aria-hidden />
            Waiting for the other {ANY_DEVICE}. Its sync service may take a minute.
          </p>
        ) : (
          <Notice tone="warning">{step.message}</Notice>
        )}
        <DialogFooter>
          <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>
          {step.step === "ended" && (
            <Button variant="outline" onClick={() => setStep(null)}>
              Type it again
            </Button>
          )}
          {step.step === "waiting" && refused && (
            <Button variant="outline" onClick={() => setRefused(null)}>
              <RefreshCw className="size-4" />
              Try again
            </Button>
          )}
        </DialogFooter>
      </>
    );
  }
  return (
    <form onSubmit={submit} className="contents">
      <DialogHeader>
        <DialogTitle>Type a code</DialogTitle>
        <DialogDescription>
          On a {ANY_DEVICE} that uses the folder, pick Add a {ANY_DEVICE} under Settings, Sync folder, and type the code it
          shows.
        </DialogDescription>
      </DialogHeader>
      <Field id="folder-code" label="Code" problem={problem}>
        <Input
          id="folder-code"
          className="font-mono uppercase"
          autoComplete="off"
          spellCheck={false}
          autoCapitalize="characters"
          value={typed}
          onChange={(event) => setTyped(event.target.value)}
        />
      </Field>
      <DialogFooter>
        <DialogClose render={<Button type="button" variant="ghost" />}>Cancel</DialogClose>
        <Button type="submit" disabled={!typed.trim()}>
          <Link2 className="size-4" />
          Join
        </Button>
      </DialogFooter>
    </form>
  );
}
