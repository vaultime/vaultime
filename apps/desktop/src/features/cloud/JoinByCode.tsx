// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useState } from "react";
import { Loader2, ScanLine, Settings } from "lucide-react";
import { Notice, PageSection } from "@/components/layout/Page";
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
import { cloudScanCode, openAppSettings } from "@/lib/tauri";
import type { LinkPreview } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { formatServerAddress } from "./backups";
import { CameraNotice } from "./CameraNotice";
import { useCloudSession } from "./cloud-context";
import { LinkDigits } from "./LinkDigits";
import { useCameraFrames } from "./scan";

type Step =
  | { kind: "scan" }
  | { kind: "found"; preview: LinkPreview }
  | { kind: "digits"; preview: LinkPreview; digits: string }
  | { kind: "ended" };

/** On a phone, signs in by the QR code a computer of the account shows, without a password. */
export function JoinByCodeSection({ onDone }: { onDone: (message: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <PageSection
      title="Join from your computer"
      description="Sign this device in with Vaultime on a computer that is signed in already, without typing a password. On the computer, open Cloud and choose Add a phone."
    >
      <Button onClick={() => setOpen(true)}>
        <ScanLine className="size-4" />
        Scan a code
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          {/* The content unmounts when the dialog closes, which stops the camera. */}
          {open && (
            <JoinByCode
              onJoined={(username) => {
                setOpen(false);
                onDone(`Signed in as ${username}.`);
              }}
            />
          )}
        </DialogContent>
      </Dialog>
    </PageSection>
  );
}

function JoinByCode({ onJoined }: { onJoined: (username: string) => void }) {
  const { joinLink, claimLink, homeNetwork } = useCloudSession();
  const [step, setStep] = useState<Step>({ kind: "scan" });
  const [hint, setHint] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { video, camera, retry } = useCameraFrames(step.kind === "scan", async (luma, width) => {
    try {
      const preview = await cloudScanCode(luma, width);
      if (!preview) return false;
      setHint(null);
      setStep({ kind: "found", preview });
      return true;
    } catch (scanError) {
      setHint(describeError(scanError));
      return false;
    }
  });

  const claimed = useEffectEvent((status: "waiting" | "joined" | "ended", preview: LinkPreview) => {
    if (status === "joined") onJoined(preview.username);
    if (status === "ended") setStep({ kind: "ended" });
  });
  useEffect(() => {
    if (step.kind !== "digits") return;
    const { preview } = step;
    let stopped = false;
    let timer = 0;
    const poll = async () => {
      try {
        const status = await claimLink();
        // The account comes in with the claim, which may take the section
        // away first, and the page still says who signed in.
        if (status === "joined") return claimed(status, preview);
        if (stopped) return;
        setError(null);
        claimed(status, preview);
        if (status !== "waiting") return;
      } catch (claimError) {
        // A claim that failed stays to try again, as the link may still go on.
        if (!stopped) setError(describeError(claimError));
        return;
      }
      if (!stopped) timer = window.setTimeout(() => void poll(), LINK_POLL_MS);
    };
    timer = window.setTimeout(() => void poll(), LINK_POLL_MS);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [step, claimLink]);

  function scanAgain() {
    setError(null);
    setHint(null);
    setStep({ kind: "scan" });
  }

  async function join(preview: LinkPreview) {
    setBusy(true);
    setError(null);
    try {
      setStep({ kind: "digits", preview, digits: await joinLink(preview.server) });
    } catch (joinError) {
      setError(describeError(joinError));
    } finally {
      setBusy(false);
    }
  }

  const problem = error && (
    <Notice tone="warning">
      {error}
      {homeNetwork === "refused" && (
        <Button
          size="sm"
          onClick={() =>
            void openAppSettings().catch((openError) =>
              setError(`Android did not open Vaultime's settings: ${describeError(openError)}`),
            )
          }
        >
          <Settings className="size-3.5" />
          Open settings
        </Button>
      )}
    </Notice>
  );
  const cancel = <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>;

  if (step.kind === "found") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>Join {step.preview.username}?</DialogTitle>
          <DialogDescription>
            On {formatServerAddress(step.preview.server)}. This {DEVICE} backs up there as a device of its own, once
            your computer let it in.
          </DialogDescription>
        </DialogHeader>
        {problem}
        <DialogFooter>
          <Button variant="ghost" onClick={scanAgain} disabled={busy}>
            Scan again
          </Button>
          <Button onClick={() => void join(step.preview)} disabled={busy}>
            {busy && <Loader2 className="size-4 animate-spin" />}
            Join
          </Button>
        </DialogFooter>
      </>
    );
  }

  if (step.kind === "digits") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>Let this {DEVICE} in on your computer</DialogTitle>
          <DialogDescription>Your computer shows the same digits. Choose Let it in there.</DialogDescription>
        </DialogHeader>
        <LinkDigits digits={step.digits} />
        {error ? (
          <Notice tone="warning">
            {error}
            <Button
              size="sm"
              onClick={() => {
                setError(null);
                setStep({ ...step });
              }}
            >
              Try again
            </Button>
          </Notice>
        ) : (
          <p className="flex items-center gap-2 text-sm text-faint">
            <Loader2 className="size-4 animate-spin" />
            Waiting for your computer
          </p>
        )}
        <DialogFooter>{cancel}</DialogFooter>
      </>
    );
  }

  if (step.kind === "ended") {
    return (
      <>
        <DialogHeader>
          <DialogTitle>The code ended</DialogTitle>
          <DialogDescription>
            Your computer turned this {DEVICE} away, or the code ran out. Show a new code on the computer and scan it.
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          {cancel}
          <Button onClick={scanAgain}>
            <ScanLine className="size-4" />
            Scan again
          </Button>
        </DialogFooter>
      </>
    );
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Scan the code</DialogTitle>
        <DialogDescription>On your computer, open Cloud in Vaultime and choose Add a phone.</DialogDescription>
      </DialogHeader>
      {camera === "starting" || camera === "on" ? (
        <>
          <video ref={video} muted playsInline className="aspect-square w-full rounded-lg bg-ink object-cover" />
          <p className="text-sm text-faint" aria-live="polite">
            {hint ?? "Hold the camera over the code."}
          </p>
        </>
      ) : (
        <CameraNotice
          camera={camera}
          retry={retry}
          instead="You can sign in with your password instead: close this and connect under Your server."
        />
      )}
      <DialogFooter>{cancel}</DialogFooter>
    </>
  );
}
