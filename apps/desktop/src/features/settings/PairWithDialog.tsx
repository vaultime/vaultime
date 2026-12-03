// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type FormEvent, useEffect, useRef, useState } from "react";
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
import { useCameraFrames } from "@/features/cloud/scan";
import { firstAddressOf } from "@/lib/pairing";
import { ANY_DEVICE, DEVICE, PHONE } from "@/lib/platform";
import {
  allowServer,
  openAppSettings,
  pairingJoinScanned,
  pairingJoinTyped,
  pairingScanCode,
} from "@/lib/tauri";
import type { PairedDevice } from "@/lib/types";
import { describeError } from "@/lib/utils";

type Step =
  | { kind: "scan" }
  | { kind: "type" }
  | { kind: "waiting" }
  // Without a retry while Android is asked again.
  | { kind: "refused"; retry?: () => void };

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
  // Cancel closes the dialog, but a computer that lets the device in still pairs it.
  const cancelled = useRef(false);
  useEffect(() => {
    cancelled.current = false;
    return () => {
      cancelled.current = true;
    };
  }, []);
  const [hint, setHint] = useState<string | null>(null);
  const [address, setAddress] = useState("");
  const [typed, setTyped] = useState("");
  const [error, setError] = useState<string | null>(null);

  /** Pairs once Android lets Vaultime into the network at home, where it asks. */
  async function pair(at: string | null, join: () => Promise<PairedDevice>) {
    setError(null);
    if (
      PHONE &&
      at &&
      !(await allowServer(`http://${at}`).catch(() => false))
    ) {
      setStep({
        kind: "refused",
        retry: () => {
          setStep({ kind: "refused" });
          void pair(at, join);
        },
      });
      return;
    }
    setStep({ kind: "waiting" });
    try {
      const device = await join();
      onPaired(device, cancelled.current);
    } catch (joinError) {
      if (cancelled.current) return;
      setError(describeError(joinError));
      setStep({ kind: PHONE && !typed ? "scan" : "type" });
    }
  }

  const { video, camera } = useCameraFrames(
    step.kind === "scan",
    async (luma, width) => {
      try {
        const text = await pairingScanCode(luma, width);
        if (!text) return false;
        setHint(null);
        void pair(firstAddressOf(text), () => pairingJoinScanned(text));
        return true;
      } catch (scanError) {
        setHint(describeError(scanError));
        return false;
      }
    },
  );

  function submit(event: FormEvent) {
    event.preventDefault();
    void pair(address.trim(), () => pairingJoinTyped(address, typed));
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
        <DialogFooter>
          {cancel}
          <Button variant="outline" onClick={() => void openAppSettings().catch(() => {})}>
            <Settings className="size-4" />
            Open settings
          </Button>
          <Button onClick={step.retry} disabled={!step.retry}>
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
      {camera === "refused" ? (
        <Notice tone="warning">
          Vaultime may not use the camera. Allow it in Android&apos;s settings,
          or type the code.
          <Button
            size="sm"
            onClick={() => void openAppSettings().catch(() => {})}
          >
            <Settings className="size-3.5" />
            Open settings
          </Button>
        </Notice>
      ) : camera === "missing" ? (
        <Notice tone="warning">
          This {DEVICE} shows no camera Vaultime can use. Type the code instead.
        </Notice>
      ) : (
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
