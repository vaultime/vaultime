// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Check, Loader2, QrCode as QrCodeIcon, RotateCcw } from "lucide-react";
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
import { QrCode } from "@/features/cloud/QrCode";
import { PAIRING_POLL_MS } from "@/lib/constants";
import { ANY_DEVICE, DEVICE } from "@/lib/platform";
import {
  pairingAnswer,
  pairingClose,
  pairingOpen,
  pairingStatus,
  protectWindow,
} from "@/lib/tauri";
import type { OpenedPairing, PairingEnd, PairingStatus } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { holdProtection } from "@/lib/window-protection";

const ENDED: Record<PairingEnd, string> = {
  expired: "The code ran out before a device paired with it.",
  turned_away: "You turned the device away.",
  known_device: `The device named this ${DEVICE} or a device Vaultime knows by other keys, so Vaultime turned it away. If one of the two lost its keys or Vaultime was set up there anew, look under Devices at home on both: where one still lists the other, pick Remove and then Forget now on its row. Then pair again.`,
  lost: "The device stopped answering or stopped pairing before it paired. Try again with a new code.",
  busy: "A backup kept Vaultime busy until the device stopped waiting, so neither paired. Try again with a new code once it finished.",
  unreachable: `This ${DEVICE} could take no connections for the code, as when its address in your network changed. Show a new code.`,
};

/** Why a code ended without a pairing, none while it goes on or paired. */
function endedWith(status: PairingStatus | null): string | null {
  if (status?.state === "ended") return ENDED[status.reason];
  if (status?.state === "failed") return status.message;
  return null;
}

/** States of a code the page keeps asking the core about. */
const LIVE = new Set<PairingStatus["state"]>(["open", "asking", "welcoming"]);

/**
 * Shows the code a phone or another PC pairs with this one by, over the
 * network at home: a QR code for a phone and the same to type. The code
 * shows only after a click, and the window stays out of screenshots and
 * shared screens while it shows. The device pairs only once the player let
 * it in here.
 */
export function AddDeviceDialog({
  open,
  onOpenChange,
  onPaired,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onPaired: (name: string) => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        {/* The content unmounts when the dialog closes, which ends its code. */}
        {open && (
          <AddDeviceContent
            onClose={() => onOpenChange(false)}
            onPaired={onPaired}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

function AddDeviceContent({
  onClose,
  onPaired,
}: {
  onClose: () => void;
  onPaired: (name: string) => void;
}) {
  const [code, setCode] = useState<OpenedPairing | null>(null);
  const [status, setStatus] = useState<PairingStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The player let the device pair, which the core still calls asking until it paired.
  const [allowed, setAllowed] = useState(false);
  const codeOpen = useRef(false);
  const mounted = useRef(true);
  // The protection `showCode` took before the code's first frame, until the
  // effect below takes it over.
  const handedHold = useRef(false);
  // Why the window is not kept out of screenshots, and whether the player shows the code anyway.
  const [exposed, setExposed] = useState<string | null>(null);
  const [shownAnyway, setShownAnyway] = useState(false);
  const state = status?.state ?? (code ? "open" : null);
  const live = state !== null && LIVE.has(state);
  const showingCode = state === "open";

  function endCode() {
    if (codeOpen.current) void pairingClose().catch(() => {});
    codeOpen.current = false;
  }
  const endOnClose = useEffectEvent(endCode);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      endOnClose();
      if (handedHold.current) void protectWindow(false).catch(() => {});
    };
  }, []);

  // Holds the protection while the code shows, the one `showCode` handed over
  // or its own.
  useEffect(() => {
    if (!showingCode) return;
    if (handedHold.current) {
      handedHold.current = false;
    } else {
      void holdProtection("the code").then((reason) => {
        if (mounted.current) setExposed(reason);
      });
    }
    return () => void protectWindow(false).catch(() => {});
  }, [showingCode]);

  const heard = useEffectEvent((next: PairingStatus | null) => {
    setStatus(next ?? { state: "ended", reason: "expired" });
    if (next?.state === "paired") {
      codeOpen.current = false;
      onPaired(next.name);
    }
  });
  useEffect(() => {
    if (!live) return;
    let stopped = false;
    let timer = 0;
    const poll = async () => {
      try {
        const next = await pairingStatus();
        if (stopped) return;
        setError(null);
        heard(next);
        if (!next || !LIVE.has(next.state)) return;
      } catch (pollError) {
        if (!stopped) setError(describeError(pollError));
      }
      if (!stopped)
        timer = window.setTimeout(() => void poll(), PAIRING_POLL_MS);
    };
    timer = window.setTimeout(() => void poll(), PAIRING_POLL_MS);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [live]);

  async function act(work: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (actError) {
      setError(describeError(actError));
    } finally {
      setBusy(false);
    }
  }

  const showCode = () =>
    act(async () => {
      setStatus(null);
      setCode(null);
      setAllowed(false);
      const opened = await pairingOpen();
      codeOpen.current = true;
      // The dialog closed while the code opened.
      if (!mounted.current) return endCode();
      // The code pairs a device, so no frame of it reaches a shared screen.
      const reason = await holdProtection("the code");
      if (!mounted.current) return void protectWindow(false).catch(() => {});
      handedHold.current = true;
      setExposed(reason);
      setShownAnyway(false);
      setCode(opened);
    });

  const answer = (allow: boolean) =>
    act(async () => {
      await pairingAnswer(allow);
      if (allow) {
        setAllowed(true);
      } else {
        endCode();
        onClose();
      }
    });

  const problem = error && <Notice tone="warning">{error}</Notice>;

  if ((status?.state === "asking" && allowed) || status?.state === "welcoming") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>Pairing with {status.name || "the device"}</DialogTitle>
          <DialogDescription>Waiting for the device to finish.</DialogDescription>
        </DialogHeader>
        <p role="status" className="flex items-center gap-2 text-sm text-faint">
          <Loader2 className="size-4 animate-spin" />
          Pairing
        </p>
        {problem}
      </>
    );
  }

  if (status?.state === "asking") {
    const name = status.name || "The device";
    return (
      <>
        <DialogHeader>
          <DialogTitle>
            {status.unproven
              ? `Let the device that says it is ${status.name || "a device you know"} pair?`
              : `Let ${status.name || "the device"} pair?`}
          </DialogTitle>
          <DialogDescription>
            {status.unproven ? "It" : name} then hands this {DEVICE} its play and takes the play of this {DEVICE}{" "}
            whenever it syncs, over your network at home.
            {status.unproven &&
              ` It could not prove it is the device Vaultime knows by that name, so its play counts only once you confirm its key under Merge.`}
          </DialogDescription>
        </DialogHeader>
        {problem}
        <DialogFooter>
          <Button
            variant="ghost"
            onClick={() => void answer(false)}
            disabled={busy}
          >
            Turn it away
          </Button>
          <Button onClick={() => void answer(true)} disabled={busy}>
            <Check className="size-4" />
            Let it pair
          </Button>
        </DialogFooter>
      </>
    );
  }

  if (status?.state === "paired") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>{status.name || "The device"} is paired</DialogTitle>
          <DialogDescription>
            It syncs with this {DEVICE} whenever both are in your network at
            home and Vaultime runs on both.
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button onClick={onClose}>Done</Button>
        </DialogFooter>
      </>
    );
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Add a device</DialogTitle>
        <DialogDescription>
          {endedWith(status) ??
            (code
              ? `Scan this code with Vaultime on your phone, or type it on another ${ANY_DEVICE}. It works for one device and only for a few minutes.`
              : `A phone or another ${ANY_DEVICE} pairs with this one over your network at home and syncs its play with it, without a server. Your system may ask whether Vaultime may take connections. Allow it for your network at home.`)}
        </DialogDescription>
      </DialogHeader>
      {showingCode && code && exposed && !shownAnyway && (
        <HiddenSecret reason={exposed} onShow={() => setShownAnyway(true)} />
      )}
      {showingCode && code && (!exposed || shownAnyway) && (
        <>
          <QrCode
            rows={code.rows}
            label="Code for your device"
            className="mx-auto w-full max-w-64"
          />
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
            <dt className="text-faint">Address</dt>
            <dd className="font-mono break-all">{code.address}</dd>
            <dt className="text-faint">Code</dt>
            <dd className="font-mono" data-layout-whole>
              {code.typed}
            </dd>
          </dl>
        </>
      )}
      {problem}
      <DialogFooter>
        <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>
        {!showingCode && (
          <Button onClick={() => void showCode()} disabled={busy}>
            {busy ? (
              <Loader2 className="size-4 animate-spin" />
            ) : status ? (
              <RotateCcw className="size-4" />
            ) : (
              <QrCodeIcon className="size-4" />
            )}
            {status ? "Show a new code" : "Show the code"}
          </Button>
        )}
      </DialogFooter>
    </>
  );
}
