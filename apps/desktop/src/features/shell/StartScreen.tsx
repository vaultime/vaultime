// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type ReactNode, useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import * as api from "@/lib/tauri";
import type { StartNotice } from "@/lib/types";
import { describeError } from "@/lib/utils";

const TITLES: Record<StartNotice["kind"], string> = {
  asks: "The database did not open",
  stopped: "Vaultime cannot start",
  restored: "Started from a backup",
};

function told(notice: StartNotice): string {
  switch (notice.kind) {
    case "asks":
      return notice.question;
    case "stopped":
      return notice.message;
    case "restored":
      return notice.note;
  }
}

/** The library, once the start screen has nothing left to say. */
export function StartGate({ notice, children }: { notice: StartNotice | null; children: ReactNode }) {
  const [shown, setShown] = useState(notice);
  return shown ? <StartScreen notice={shown} onDone={setShown} /> : children;
}

/**
 * What a phone says before the library where the desktop shows a message
 * box: a database that did not open, or a start from a backup. `onDone`
 * gets what to say next, null once the library can show.
 */
export function StartScreen({
  notice,
  onDone,
}: {
  notice: StartNotice;
  onDone: (next: StartNotice | null) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function restore() {
    setBusy(true);
    setError(null);
    try {
      onDone(await api.startFromBackup());
    } catch (restoreError) {
      setError(describeError(restoreError));
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="flex min-h-screen items-center justify-center bg-window p-4 text-text">
      <section aria-labelledby="start-title" className="panel w-full max-w-lg p-7">
        <h1 id="start-title" className="font-display text-title leading-tight">
          {TITLES[notice.kind]}
        </h1>
        <p className="mt-4 font-prose text-lead break-words whitespace-pre-line text-soft">{told(notice)}</p>
        {notice.kind === "asks" && (
          <div className="mt-6 flex flex-col items-start gap-3">
            <Button onClick={() => void restore()} disabled={busy}>
              {busy && <Loader2 className="animate-spin" />}
              Restore the backup
            </Button>
            <p className="text-meta text-faint">To leave the database as it is, close Vaultime.</p>
          </div>
        )}
        {notice.kind === "restored" && (
          <Button className="mt-6" onClick={() => onDone(null)}>
            Continue
          </Button>
        )}
        {error && (
          <p role="alert" className="mt-4 text-ui text-destructive [overflow-wrap:anywhere]">
            {error}
          </p>
        )}
      </section>
    </main>
  );
}
