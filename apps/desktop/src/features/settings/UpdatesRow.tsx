// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Download, ExternalLink, Loader2, RefreshCw } from "lucide-react";
import { PageRow } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { RESTART_BY_HAND, useFocusOnceInstalled, useUpdates } from "@/features/updates/update-context";
import { DOWNLOAD_PAGE_URL, UPDATE_SPOKEN_STEP_PERCENT } from "@/lib/constants";
import { openUrl } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { formatClockTime } from "@/lib/time";
import type { UpdateStep } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";

/**
 * Updates that come from elsewhere. The core asks the website for a newer
 * version only while this row is open, and only a build without the updater
 * asks at all, while a package manager brings its own.
 */
function ManagedUpdatesRow({ managedBy }: { managedBy: string }) {
  const [newer, setNewer] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    api
      .newerRelease()
      .then((version) => {
        if (!cancelled) setNewer(version);
      })
      .catch((error) => {
        if (!cancelled) setFailure(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (!newer) {
    const comes = `Updates come through ${managedBy}.`;
    return (
      <PageRow
        label="Updates"
        hint={failure ? `${comes} Vaultime could not ask the website for a newer version: ${failure}` : comes}
      />
    );
  }
  return (
    <PageRow label="Updates" hint={`Version ${newer} is out. It installs over this one.`}>
      <Button size="sm" onClick={() => openUrl(DOWNLOAD_PAGE_URL).catch(logFailure("opening the download page"))}>
        <ExternalLink className="size-3.5" />
        Download page
      </Button>
    </PageRow>
  );
}

/** What the row says while `version` installs, by its `step`, the download's share rounded down to steps of `stepPercent`. */
function installingHint(version: string | null, step: UpdateStep | null, stepPercent = 1): string {
  const restarts = "Vaultime restarts when it is done.";
  if (step?.step !== "downloading") return `Installing version ${version}. ${restarts}`;
  if (step.percent === null) return `Downloading version ${version}. ${restarts}`;
  const percent = Math.floor(step.percent / stepPercent) * stepPercent;
  return `Downloading version ${version}, ${percent} %. ${restarts}`;
}

/** Where the update check stands, with a button to look now or to install. */
export function UpdatesRow() {
  const { status, version, step, error, checkedAt, managedBy, check, install } = useUpdates();
  useFocusOnceInstalled(status);

  if (managedBy) return <ManagedUpdatesRow managedBy={managedBy} />;

  const hint =
    status === "checking"
      ? "Looking for a new version."
      : status === "installing"
        ? installingHint(version, step)
        : status === "installed"
          ? `Version ${version} is installed, but Vaultime did not restart. ${RESTART_BY_HAND}`
          : status === "failed"
            ? `That did not work: ${error ?? "no answer from the update server"}.`
            : status === "available"
              ? `Version ${version} is ready to install.`
              : status === "current" && checkedAt
                ? `Vaultime is up to date. Checked at ${formatClockTime(checkedAt)}.`
                : "Checked when Vaultime starts and every few hours.";

  const busy = status === "checking" || status === "installing";
  return (
    <PageRow
      label="Updates"
      hint={
        // Both regions are there before they fill, as words that come with their region may go unheard.
        <>
          {/* A screen reader hears the hint as it changes. */}
          <span role="status">
            {status === "installing" ? (
              // It hears the download's share at every step, not at every percent. The
              // spoken copy keeps its node, so a step is not said again as the percent moves on.
              <>
                <span aria-hidden="true">{hint}</span>
                <span className="sr-only">{installingHint(version, step, UPDATE_SPOKEN_STEP_PERCENT)}</span>
              </>
            ) : (
              status !== "failed" && hint
            )}
          </span>
          {/* A failure is said at once, as it ends what the player asked for. */}
          <span role="alert" className="text-amber">
            {status === "failed" && hint}
          </span>
        </>
      }
    >
      {/* A busy button keeps the focus, which a disabled one would drop. An installed version leaves nothing to do here. */}
      {status === "installed" ? undefined : version && status !== "checking" ? (
        <Button size="sm" onClick={() => void install()} disabled={busy} focusableWhenDisabled>
          {status === "installing" ? <Loader2 className="size-3.5 animate-spin" /> : <Download className="size-3.5" />}
          Update and restart
        </Button>
      ) : (
        <Button variant="outline" size="sm" onClick={() => void check()} disabled={busy} focusableWhenDisabled>
          {busy ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
          Check now
        </Button>
      )}
    </PageRow>
  );
}
