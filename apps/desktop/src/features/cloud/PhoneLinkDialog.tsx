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
import { LINK_POLL_MS } from "@/lib/constants";
import { DEVICE } from "@/lib/platform";
import { protectWindow } from "@/lib/tauri";
import type { LinkEnd, LinkStatus, OpenedLink } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { holdProtection } from "@/lib/window-protection";
import { useCloudSession } from "./cloud-context";
import { LinkDigits } from "./LinkDigits";
import { QrCode } from "./QrCode";

const ENDED: Record<LinkEnd, string> = {
  expired: "The code ran out before a phone joined with it.",
  second_phone: "A second phone used the code, so it no longer works.",
  unreadable: "The phone sent something Vaultime could not read.",
  known_device: `The phone named this ${DEVICE}, so Vaultime turned it away.`,
};

/** States of a link the page keeps asking the core about. */
const LIVE = new Set<LinkStatus["state"]>(["waiting", "asking", "letting_in"]);

/**
 * Shows a QR code a phone joins this PC's account with. The code shows only
 * after a click, and the window stays out of screenshots and shared screens
 * while it shows, or the code stays hidden until the player shows it anyway.
 * The phone gets in only once the player saw the same digits on both and let
 * it in here.
 */
export function PhoneLinkDialog({
  open,
  onOpenChange,
  onJoined,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onJoined: () => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        {/* The content unmounts when the dialog closes, which ends its link. */}
        {open && <PhoneLinkContent onClose={() => onOpenChange(false)} onJoined={onJoined} />}
      </DialogContent>
    </Dialog>
  );
}

function PhoneLinkContent({ onClose, onJoined }: { onClose: () => void; onJoined: () => void }) {
  const { openLink, linkStatus, approveLink, closeLink } = useCloudSession();
  const [link, setLink] = useState<OpenedLink | null>(null);
  const [status, setStatus] = useState<LinkStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A link the server may still hold, which closing the dialog ends.
  const linkOpen = useRef(false);
  const closed = useRef(false);
  // The protection `showCode` took before the code's first frame, until the effect below takes it over.
  const handedHold = useRef(false);
  // Why the window is not kept out of screenshots, and whether the player shows the code anyway.
  const [exposed, setExposed] = useState<string | null>(null);
  const [shownAnyway, setShownAnyway] = useState(false);
  const state = status?.state ?? (link ? "waiting" : null);
  const live = state !== null && LIVE.has(state);
  const showingCode = state === "waiting";

  function endLink() {
    if (linkOpen.current) void closeLink().catch(() => {});
    linkOpen.current = false;
  }
  const endOnClose = useEffectEvent(endLink);
  useEffect(() => {
    closed.current = false;
    return () => {
      closed.current = true;
      endOnClose();
      if (handedHold.current) void protectWindow(false).catch(() => {});
    };
  }, []);

  // Holds the protection while the code shows, the one `showCode` handed over or its own.
  useEffect(() => {
    if (!showingCode) return;
    if (handedHold.current) {
      handedHold.current = false;
    } else {
      void holdProtection("the code").then((reason) => {
        if (!closed.current) setExposed(reason);
      });
    }
    return () => void protectWindow(false).catch(() => {});
  }, [showingCode]);

  const heard = useEffectEvent((next: LinkStatus) => {
    // An answer the poll asked for before the player let the phone in never takes that back.
    const before = next.state === "asking" || next.state === "waiting";
    setStatus((current) => (before && current?.state === "letting_in" ? current : next));
    if (next.state === "joined" || next.state === "ended") linkOpen.current = false;
    if (next.state === "joined") onJoined();
  });
  useEffect(() => {
    if (!live) return;
    let stopped = false;
    let timer = 0;
    const poll = async () => {
      try {
        const next = await linkStatus();
        if (stopped) return;
        setError(null);
        heard(next);
        if (!LIVE.has(next.state)) return;
      } catch (pollError) {
        if (!stopped) setError(describeError(pollError));
      }
      if (!stopped) timer = window.setTimeout(() => void poll(), LINK_POLL_MS);
    };
    timer = window.setTimeout(() => void poll(), LINK_POLL_MS);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [live, linkStatus]);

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
      setLink(null);
      const opened = await openLink();
      linkOpen.current = true;
      // The dialog closed while the link opened.
      if (closed.current) return endLink();
      // The code holds the link's secret, so no frame of it reaches a shared screen.
      const reason = await holdProtection("the code");
      if (closed.current) return void protectWindow(false).catch(() => {});
      handedHold.current = true;
      setExposed(reason);
      setShownAnyway(false);
      setLink(opened);
    });

  const letIn = (name: string) =>
    act(async () => {
      await approveLink();
      setStatus({ state: "letting_in", name });
    });

  const turnAway = () =>
    act(async () => {
      endLink();
      onClose();
    });

  const problem = error && <Notice tone="warning">{error}</Notice>;

  if (status?.state === "asking") {
    const name = status.name || "the phone";
    return (
      <>
        <DialogHeader>
          <DialogTitle>{status.unproven ? `Let the phone that says it is ${name} in?` : `Let ${name} in?`}</DialogTitle>
          <DialogDescription>
            Only if your phone shows these digits. It then gets the key to your backups and backs up as a device of its
            own.
            {status.unproven &&
              ` It could not prove it is the device Vaultime knows by that name, so its play counts only once you confirm its key under Merge.`}
          </DialogDescription>
        </DialogHeader>
        <LinkDigits digits={status.digits} />
        {problem}
        <DialogFooter>
          <Button variant="ghost" onClick={() => void turnAway()} disabled={busy}>
            Turn it away
          </Button>
          <Button onClick={() => void letIn(status.name)} disabled={busy}>
            <Check className="size-4" />
            Let it in
          </Button>
        </DialogFooter>
      </>
    );
  }

  if (status?.state === "letting_in" || status?.state === "joined") {
    const name = status.name || "Your phone";
    const joined = status.state === "joined";
    return (
      <>
        <DialogHeader>
          <DialogTitle>{joined ? `${name} joined` : `Letting ${status.name || "the phone"} in`}</DialogTitle>
          <DialogDescription>
            {joined
              ? `It backs up as a device of its own. From now on its play comes in here by itself within the hour after it backed up, which it does while Vaultime is open on it, and this ${DEVICE}'s play reaches it with its cloud backup, once a day and, while Vaultime runs, within the hour after you played on it.`
              : "Waiting for the phone to sign in."}
          </DialogDescription>
        </DialogHeader>
        {!joined && (
          <p className="flex items-center gap-2 text-sm text-faint">
            <Loader2 className="size-4 animate-spin" />
            Signing in
          </p>
        )}
        {problem}
        <DialogFooter>
          {joined ? (
            <Button onClick={onClose}>Done</Button>
          ) : (
            <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>
          )}
        </DialogFooter>
      </>
    );
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Add a phone</DialogTitle>
        <DialogDescription>
          {status?.state === "ended"
            ? ENDED[status.reason]
            : link
              ? "Scan this code with Vaultime on your phone. It works for one phone and only for a few minutes."
              : "Your phone joins this account without a password and backs up as a device of its own. On the phone, turn on Use cloud backup in Vaultime under Settings, Cloud backup, then open Cloud and tap Scan a code."}
        </DialogDescription>
      </DialogHeader>
      {showingCode &&
        link &&
        (exposed && !shownAnyway ? (
          <HiddenSecret reason={exposed} onShow={() => setShownAnyway(true)} />
        ) : (
          <QrCode rows={link.rows} label="Code for your phone" className="mx-auto w-full max-w-64" />
        ))}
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
