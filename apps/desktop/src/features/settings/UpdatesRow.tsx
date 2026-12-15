// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Download, ExternalLink, Loader2, RefreshCw } from "lucide-react";
import { PageRow } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useUpdates } from "@/features/updates/update-context";
import { DOWNLOAD_PAGE_URL } from "@/lib/constants";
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

/** What the row says while `version` installs, by its `step`. */
function installingHint(version: string | null, step: UpdateStep | null): string {
  const restarts = "Vaultime restarts when it is done.";
  if (step?.step !== "downloading") return `Installing version ${version}. ${restarts}`;
  if (step.percent === null) return `Downloading version ${version}. ${restarts}`;
  return `Downloading version ${version}, ${step.percent} %. ${restarts}`;
}

/** Where the update check stands, with a button to look now or to install. */
export function UpdatesRow() {
  const { status, version, step, error, checkedAt, managedBy, check, install } = useUpdates();

  if (managedBy) return <ManagedUpdatesRow managedBy={managedBy} />;

  const hint =
    status === "checking"
      ? "Looking for a new version."
      : status === "installing"
        ? installingHint(version, step)
        : status === "failed"
          ? `That did not work: ${error ?? "no answer from the update server"}.`
          : status === "available"
            ? `Version ${version} is ready to install.`
            : status === "current" && checkedAt
              ? `Vaultime is up to date. Checked at ${formatClockTime(checkedAt)}.`
              : "Checked when Vaultime starts and every few hours.";

  const busy = status === "checking" || status === "installing";
  return (
    <PageRow label="Updates" hint={<span className={status === "failed" ? "text-amber" : undefined}>{hint}</span>}>
      {version && status !== "checking" ? (
        <Button size="sm" onClick={() => void install()} disabled={busy}>
          {status === "installing" ? <Loader2 className="size-3.5 animate-spin" /> : <Download className="size-3.5" />}
          Update and restart
        </Button>
      ) : (
        <Button variant="outline" size="sm" onClick={() => void check()} disabled={busy}>
          {busy ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
          Check now
        </Button>
      )}
    </PageRow>
  );
}
