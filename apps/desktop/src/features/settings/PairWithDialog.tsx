// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type FormEvent, useState } from "react";
import { Keyboard, Link2, Loader2, RefreshCw, ScanLine, Settings } from "lucide-react";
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
import { CameraNotice } from "@/features/cloud/CameraNotice";
import { useCameraFrames } from "@/features/cloud/scan";
import { firstAddressOf } from "@/lib/pairing";
import { ANY_DEVICE, DEVICE, PHONE } from "@/lib/platform";
import { openAppSettings, pairingJoinScanned, pairingJoinTyped, pairingScanCode } from "@/lib/tauri";
import type { PairedDevice } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { useAttempts, within } from "./pair-attempts";

type Step =
  | { kind: "scan" }
  | { kind: "type" }
  | { kind: "waiting" }
  | { kind: "refused"; retry: () => void };

/**
 * Pairs this device with a computer over the network at home: a phone by
 * the QR code the computer shows, or by the code typed, as a PC does. The
 * computer lets it in, then the two sync.
 */
export function PairWithDialog({
  open,
  onOpenChange,
  onPaired,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onPaired: (device: PairedDevice, cancelled: boolean) => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        {/* The content unmounts when the dialog closes, which stops the camera. */}
        {open && <PairWith onPaired={onPaired} />}
      </DialogContent>
    </Dialog>
  );
}

function PairWith({
  onPaired,
}: {
  onPaired: (device: PairedDevice, cancelled: boolean) => void;
}) {
  const [step, setStep] = useState<Step>({ kind: PHONE ? "scan" : "type" });
  // Each tap on Pair is an attempt of its own, which closing the dialog or
  // the next tap ends. Cancel ends its pairing until this device accepted
  // the computer, after which it pairs as the computer let it.
  const attempts = useAttempts();
  const [hint, setHint] = useState<string | null>(null);
  const [address, setAddress] = useState("");
  const [typed, setTyped] = useState("");
  const [error, setError] = useState<string | null>(null);

  /**
   * Pairs once Android lets Vaultime into the network at home, where it
   * asks. A question that fails says so where it was asked, a pairing that
   * fails goes back to the code. An attempt that ended runs nothing more.
   */
  async function pair(at: string | null, join: (attempt: string) => Promise<PairedDevice>) {
    const attempt = attempts.begin();
    setError(null);
    let joined = false;
    try {
      if (PHONE && at && !(await within(attempt, attempts.ask(attempt, at)))) {
        setStep({ kind: "refused", retry: () => void pair(at, join) });
        return;
      }
      setStep({ kind: "waiting" });
      joined = true;
      // Not within the attempt, as a pairing the computer let in once this
      // device accepted it goes through after Cancel too.
      const device = await attempts.join(attempt, join);
      onPaired(device, attempt.signal.aborted);
    } catch (failed) {
      if (attempt.signal.aborted) return;
      setError(describeError(failed));
      if (joined) setStep({ kind: PHONE && !typed ? "scan" : "type" });
    } finally {
      attempts.finish(attempt);
    }
  }

  // The camera rests while an attempt runs and starts again once it ended
  // without a pairing.
  const { video, camera, retry } = useCameraFrames(
    step.kind === "scan" && !attempts.running,
    async (luma, width) => {
      try {
        const text = await pairingScanCode(luma, width);
        if (!text) return false;
        setHint(null);
        void pair(firstAddressOf(text), (attempt) => pairingJoinScanned(attempt, text));
        return true;
      } catch (scanError) {
        setHint(describeError(scanError));
        return false;
      }
    },
  );

  function submit(event: FormEvent) {
    event.preventDefault();
    void pair(address.trim(), (attempt) => pairingJoinTyped(attempt, address, typed));
  }

  const problem = error && <Notice tone="warning">{error}</Notice>;
  const cancel = (
    <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>
  );
  // A phone pairs with a computer, a PC with another PC.
  const other = PHONE ? "your computer" : `the other ${ANY_DEVICE}`;
  const where = `On ${other}, open Settings in Vaultime and choose Add a device.`;

  if (step.kind === "waiting") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>
            Let this {DEVICE} pair on {other}
          </DialogTitle>
          <DialogDescription>
            {PHONE ? "Your computer" : `The other ${ANY_DEVICE}`} asks whether this{" "}
            {DEVICE} may pair. Choose Let it pair there.
          </DialogDescription>
        </DialogHeader>
        <p role="status" className="flex items-center gap-2 text-sm text-faint">
          <Loader2 className="size-4 animate-spin" />
          Waiting for {other}
        </p>
        <DialogFooter>{cancel}</DialogFooter>
      </>
    );
  }

  if (step.kind === "refused") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>Allow Nearby devices</DialogTitle>
          <DialogDescription>
            Android keeps Vaultime from your computer at home until you allow
            Nearby devices for it.
          </DialogDescription>
        </DialogHeader>
        {problem}
        <DialogFooter>
          {cancel}
          <Button
            variant="outline"
            onClick={() =>
              void openAppSettings().catch((openError) =>
                setError(`Android did not open Vaultime's settings: ${describeError(openError)}`),
              )
            }
          >
            <Settings className="size-4" />
            Open settings
          </Button>
          <Button onClick={step.retry}>
            <RefreshCw className="size-4" />
            Try again
          </Button>
        </DialogFooter>
      </>
    );
  }

  if (step.kind === "type") {
    return (
      <form onSubmit={submit} className="contents">
        <DialogHeader>
          <DialogTitle>
            {PHONE ? "Pair with your computer" : `Pair with another ${ANY_DEVICE}`}
          </DialogTitle>
          <DialogDescription>
            {where} Type the address and the code it shows.
            {!PHONE &&
              ` Setting this ${DEVICE} up again? Restore its backup before you pair, so it keeps its place.`}
          </DialogDescription>
        </DialogHeader>
        <Field id="pair-address" label="Address">
          <Input
            id="pair-address"
            className="font-mono"
            autoComplete="off"
            spellCheck={false}
            inputMode="url"
            placeholder="192.168.1.20:41234"
            value={address}
            onChange={(event) => setAddress(event.target.value)}
          />
        </Field>
        <Field id="pair-code" label="Code">
          <Input
            id="pair-code"
            className="font-mono uppercase"
            autoComplete="off"
            spellCheck={false}
            autoCapitalize="characters"
            value={typed}
            onChange={(event) => setTyped(event.target.value)}
          />
        </Field>
        {problem}
        <DialogFooter>
          {PHONE ? (
            <Button
              type="button"
              variant="ghost"
              onClick={() => setStep({ kind: "scan" })}
            >
              <ScanLine className="size-4" />
              Scan instead
            </Button>
          ) : (
            cancel
          )}
          <Button type="submit" disabled={!address.trim() || !typed.trim()}>
            <Link2 className="size-4" />
            Pair
          </Button>
        </DialogFooter>
      </form>
    );
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Scan the code</DialogTitle>
        <DialogDescription>{where}</DialogDescription>
      </DialogHeader>
      {camera === "starting" || camera === "on" ? (
        <>
          <video
            ref={video}
            muted
            playsInline
            className="aspect-square w-full rounded-lg bg-ink object-cover"
          />
          <p className="text-sm text-faint" aria-live="polite">
            {hint ?? "Hold the camera over the code."}
          </p>
        </>
      ) : (
        <CameraNotice
          camera={camera}
          retry={retry}
          instead="You can type the code instead."
        />
      )}
      {problem}
      <DialogFooter>
        {cancel}
        <Button variant="outline" onClick={() => setStep({ kind: "type" })}>
          <Keyboard className="size-4" />
          Type the code
        </Button>
      </DialogFooter>
    </>
  );
}
