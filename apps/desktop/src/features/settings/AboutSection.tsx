// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Bug, Copy, Download, ExternalLink, FolderOpen, Newspaper, ScrollText } from "lucide-react";
import { ErrorLine } from "@/components/layout/ErrorLine";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useAppearance } from "@/features/appearance/appearance-context";
import { useSettings } from "@/features/settings/settings-context";
import { NoticesDialog } from "@/features/settings/NoticesDialog";
import { UpdatesRow } from "@/features/settings/UpdatesRow";
import { WhatsNewDialog } from "@/features/updates/WhatsNewDialog";
import { COPYRIGHT_NOTICE, ISSUE_FORM_URL, REPORT_COPIED_NOTE_MS, VAULTIME_URL } from "@/lib/constants";
import { windowSize } from "@/lib/page-environment";
import { DEVICE, openUrl, PHONE, saveFile } from "@/lib/platform";
import { reportDetails } from "@/lib/report";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { TrackingDiagnostics } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import type { Release } from "@/lib/whats-new";
import { useWindowClass } from "@/lib/window-class";

const LINKS = [
  { label: "Website", url: VAULTIME_URL },
  { label: "Changelog", url: `${VAULTIME_URL}/changelog.html` },
  { label: "Privacy policy", url: `${VAULTIME_URL}/privacy.html` },
];

/** The text file a phone saves its log into. */
const TEXT_FILES = [{ name: "Text", extensions: ["txt"] }];

/** The text size a phone asks for, which its activity sets on the root before the page starts. */
function phoneTextScale(): string | null {
  return getComputedStyle(document.documentElement).getPropertyValue("--os-text-scale").trim() || null;
}

/** The version, updates, the license and what a player needs to report a problem. */
export function AboutSection({
  version,
  versionError = null,
  diagnostics,
  release,
  showingWhatsNew,
  onShowWhatsNew,
}: {
  version: string | null;
  /** Why the version could not be read. */
  versionError?: string | null;
  diagnostics: TrackingDiagnostics | null;
  /** The changes of this version, once they are read. */
  release: Release | null;
  showingWhatsNew: boolean;
  onShowWhatsNew: (showing: boolean) => void;
}) {
  const { save } = useSettings();
  const { appearance } = useAppearance();
  const windowClass = useWindowClass();
  const [showingNotices, setShowingNotices] = useState(false);
  // How the last copy went, a new one each time so its note shows anew. Its row says so, in view of the button.
  const [copy, setCopy] = useState<{ copied: boolean } | null>(null);
  // How the last try to open or save the logs went. A phone saves them from the row of a report, which says so.
  const [logs, setLogs] = useState<{ note: string; failed: boolean } | null>(null);

  useEffect(() => {
    if (!copy?.copied) return;
    const timer = setTimeout(() => setCopy(null), REPORT_COPIED_NOTE_MS);
    return () => clearTimeout(timer);
  }, [copy]);

  async function copyDetails() {
    if (PHONE) setLogs(null);
    const size = windowSize() ?? { width: window.innerWidth, height: window.innerHeight };
    const text = reportDetails({
      version,
      diagnostics,
      phone: PHONE,
      windowClass,
      ...size,
      // A phone follows the text size of its system, a PC the one picked in Appearance.
      textSize: PHONE ? phoneTextScale() : `${appearance.textSize} %`,
    });
    try {
      await navigator.clipboard.writeText(text);
      setCopy({ copied: true });
    } catch {
      setCopy({ copied: false });
    }
  }

  function openLogs() {
    setLogs(null);
    api.openLogFolder().catch((error) => setLogs({ note: describeError(error), failed: true }));
  }

  // A phone's log folder stays inside the app, so it saves the logs as one file.
  async function saveLogs() {
    setLogs(null);
    setCopy(null);
    try {
      const savedTo = await saveFile({ defaultPath: "vaultime-log.txt", filters: TEXT_FILES }, (path) => api.saveLogs(path));
      if (savedTo) setLogs({ note: `Saved to ${savedTo}.`, failed: false });
    } catch (error) {
      setLogs({ note: describeError(error), failed: true });
    }
  }

  return (
    <PageSection title="About">
      <PageRow label="Version">
        {version === null && versionError ? (
          <ErrorLine className="text-sm">Vaultime could not read its version: {versionError}</ErrorLine>
        ) : (
          <span className="font-mono">{version ?? "unknown"}</span>
        )}
      </PageRow>
      <UpdatesRow />
      <PageRow
        label="Report a problem"
        hint={
          <span role="status" className={copy?.copied === false || (PHONE && logs?.failed) ? "text-amber" : undefined}>
            {PHONE && logs
              ? logs.note
              : copy === null
                ? `Copy the details of this ${DEVICE} first and paste them into the form on GitHub. They name no games, folders or accounts.${PHONE ? " The log names games and folders." : ""}`
                : copy.copied
                  ? "Copied. Paste them into the form under Details from Vaultime."
                  : "This system does not let Vaultime use the clipboard."}
          </span>
        }
      >
        <span className="flex flex-wrap justify-end gap-2">
          <Button variant="outline" size="sm" onClick={() => void copyDetails()}>
            <Copy className="size-3.5" />
            Copy details
          </Button>
          <Button variant="outline" size="sm" onClick={() => openUrl(ISSUE_FORM_URL).catch(logFailure("opening the issue form"))}>
            <Bug className="size-3.5" />
            Open the form
          </Button>
          {/* A phone's log stays inside the app, so its report saves the log here, which keeps the page short. */}
          {PHONE && (
            <Button variant="outline" size="sm" onClick={() => void saveLogs()}>
              <Download className="size-3.5" />
              Save the log
            </Button>
          )}
        </span>
      </PageRow>
      {!PHONE && (
        <PageRow
          label="Logs"
          hint={
            <span role="status" className={logs?.failed ? "text-amber" : undefined}>
              {logs?.note ?? "What Vaultime did, for a report. They name games and folders, so look through them before you share them."}
            </span>
          }
        >
          <Button variant="outline" size="sm" onClick={openLogs}>
            <FolderOpen className="size-3.5" />
            Open the log folder
          </Button>
        </PageRow>
      )}
      <PageRow label="Copyright">{COPYRIGHT_NOTICE}</PageRow>
      <PageRow label="License">GPL 3.0 or later</PageRow>
      <div className="mt-5 flex flex-wrap gap-2">
        {LINKS.map((link) => (
          <Button key={link.url} variant="outline" size="sm" onClick={() => openUrl(link.url).catch(logFailure(`opening ${link.url}`))}>
            <ExternalLink className="size-3.5" />
            {link.label}
          </Button>
        ))}
        {release && (
          <Button variant="outline" size="sm" onClick={() => onShowWhatsNew(true)}>
            <Newspaper className="size-3.5" />
            What's new
          </Button>
        )}
        <Button variant="outline" size="sm" onClick={() => setShowingNotices(true)}>
          <ScrollText className="size-3.5" />
          Third-party notices
        </Button>
      </div>
      {showingNotices && <NoticesDialog onClose={() => setShowingNotices(false)} />}
      {release && showingWhatsNew && (
        <WhatsNewDialog
          release={release}
          onClose={() => {
            onShowWhatsNew(false);
            // Seen here, the line over the page goes too.
            save(SETTINGS.whatsNewSeen, release.version).catch(() => {});
          }}
        />
      )}
    </PageSection>
  );
}
