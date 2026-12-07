// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type ReactNode, useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { PhoneAppList } from "@/features/phone/PhoneAppList";
import { usePhoneApps } from "@/features/phone/use-phone-apps";
import { ANDROID_LAUNCHER } from "@/lib/constants";
import { DEVICE } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { describeError, logFailure } from "@/lib/utils";
import { plural } from "@/lib/words";

type Step = "checking" | "access" | "games" | "done";

/** What the setup shows: usage access first, then games, nothing once both are there. */
async function nextStep(): Promise<Step> {
  if (!(await api.usageAccess())) return "access";
  const games = await api.listGames();
  const phoneGames = games.some((game) => game.launcher_source === ANDROID_LAUNCHER && game.origin_device_id === null);
  return phoneGames ? "done" : "games";
}

/**
 * The library once the phone can count play: with usage access and games
 * picked. Until then the setup asks for both, which the player can put off
 * until the next start.
 */
export function PhoneSetupGate({ children }: { children: ReactNode }) {
  const [step, setStep] = useState<Step>("checking");

  useEffect(() => {
    nextStep()
      .then(setStep)
      .catch((checkError) => {
        // The library still works without the phone's record.
        logFailure("checking what the phone can count")(checkError);
        setStep("done");
      });
  }, []);

  if (step === "checking") return null;
  if (step === "done") return children;
  return <PhoneSetup step={step} onStep={setStep} />;
}

function PhoneSetup({ step, onStep }: { step: "access" | "games"; onStep: (step: Step) => void }) {
  return (
    <main className="flex min-h-screen items-center justify-center bg-window p-4 text-text">
      <section aria-labelledby="setup-title" className="panel flex max-h-[calc(100vh-2rem)] w-full max-w-lg flex-col p-7">
        {step === "access" ? <AccessStep onStep={onStep} /> : <GamesStep onStep={onStep} />}
      </section>
    </main>
  );
}

function AccessStep({ onStep }: { onStep: (step: Step) => void }) {
  const [asked, setAsked] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Back from Android's settings, the page shows again.
  useEffect(() => {
    if (!asked) return;
    function onVisible() {
      if (document.visibilityState !== "visible") return;
      nextStep()
        .then((next) => {
          if (next !== "access") onStep(next);
        })
        .catch((checkError) => setError(describeError(checkError)));
    }
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, [asked, onStep]);

  async function ask() {
    setError(null);
    try {
      await api.openUsageAccess();
      setAsked(true);
    } catch (openError) {
      setError(describeError(openError));
    }
  }

  return (
    <>
      <h1 id="setup-title" className="font-display text-title leading-tight">
        Count the games you play here
      </h1>
      <p className="mt-4 font-prose text-lead text-soft">
        Android keeps a record of which app was in front and when. Vaultime reads it for the games you pick, writes your
        sessions from it and keeps them on this {DEVICE}. It keeps nothing about other apps.
      </p>
      <p className="mt-3 text-ui text-faint">
        Android calls this usage access. Turn it on for Vaultime on the page that opens, then come back.
      </p>
      {asked && (
        <Notice className="mt-5">
          <p>
            Did Android deny the access or keep the switch grey? It holds usage access back for apps installed from a
            file. In App info, tap the menu in its corner, choose Allow restricted settings and try again.
          </p>
          <Button
            variant="outline"
            size="sm"
            className="mt-3"
            onClick={() => void api.openAppInfo().catch(logFailure("opening App info"))}
          >
            Open App info
          </Button>
        </Notice>
      )}
      {error && (
        <p role="alert" className="mt-4 text-ui text-destructive">
          {error}
        </p>
      )}
      <div className="mt-6 flex flex-wrap items-center gap-2">
        <Button onClick={() => void ask()}>Give usage access</Button>
        <Button variant="ghost" onClick={() => onStep("done")}>
          Not now
        </Button>
      </div>
    </>
  );
}

function GamesStep({ onStep }: { onStep: (step: Step) => void }) {
  const phone = usePhoneApps(true);

  async function add() {
    if (await phone.add()) onStep("done");
  }

  return (
    <>
      <h1 id="setup-title" className="font-display text-title leading-tight">
        Pick your games
      </h1>
      <p className="mt-4 font-prose text-lead text-soft">
        Apps that call themselves games come first. Vaultime brings in what Android still knows of their last days.
      </p>
      <p className="mt-3 text-ui text-faint">
        Setting Vaultime up again on this {DEVICE}? Tap Not now, pair it or join your account first, then pick your
        games, so the days it counted before count only once.
      </p>
      {phone.error && (
        <p role="alert" className="mt-4 text-ui text-destructive">
          {phone.error}
        </p>
      )}
      <div className="mt-4 min-h-0 flex-1 overflow-y-auto">
        <PhoneAppList apps={phone.apps ? phone.shown : null} picked={phone.picked} onToggle={phone.toggle} />
      </div>
      <label className="mt-3 flex items-center gap-2 text-ui text-soft">
        <input
          type="checkbox"
          checked={phone.everyApp}
          onChange={(event) => phone.setEveryApp(event.target.checked)}
          className="accent-accent"
        />
        Show every app, as many games do not call themselves one
      </label>
      <div className="mt-6 flex flex-wrap items-center gap-2">
        <Button onClick={() => void add()} disabled={phone.adding || phone.pickedCount === 0}>
          {phone.adding && <Loader2 className="animate-spin" />}
          {phone.adding ? "Adding" : `Add ${plural(phone.pickedCount, "game")}`}
        </Button>
        <Button variant="ghost" onClick={() => onStep("done")}>
          Not now
        </Button>
      </div>
    </>
  );
}
