// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Bug, Copy, ExternalLink, FolderOpen, ScrollText, Sparkles } from "lucide-react";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useAppearance } from "@/features/appearance/appearance-context";
import { useSettings } from "@/features/settings/settings-context";
import { NoticesDialog } from "@/features/settings/NoticesDialog";
import { UpdatesRow } from "@/features/settings/UpdatesRow";
import { WhatsNewDialog } from "@/features/updates/WhatsNewDialog";
import { COPYRIGHT_NOTICE, ISSUE_FORM_URL, VAULTIME_URL } from "@/lib/constants";
import { windowSize } from "@/lib/page-environment";
import { DEVICE, openUrl, PHONE } from "@/lib/platform";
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

/** The text size a phone asks for, which its activity sets on the root before the page starts. */
function phoneTextScale(): string | null {
  return getComputedStyle(document.documentElement).getPropertyValue("--os-text-scale").trim() || null;
}

/** The version, updates, the license and what a player needs to report a problem. */
export function AboutSection({
  version,
  diagnostics,
  release,
  showingWhatsNew,
  onShowWhatsNew,
  onError,
}: {
  version: string | null;
  diagnostics: TrackingDiagnostics | null;
  /** The changes of this version, once they are read. */
  release: Release | null;
  showingWhatsNew: boolean;
  onShowWhatsNew: (showing: boolean) => void;
  onError: (message: string) => void;
}) {
  const { save } = useSettings();
  const { appearance } = useAppearance();
  const windowClass = useWindowClass();
  const [showingNotices, setShowingNotices] = useState(false);
  const [copied, setCopied] = useState(false);

  async function copyDetails() {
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
      setCopied(true);
    } catch {
      onError("This system does not let Vaultime use the clipboard.");
    }
  }

  return (
    <PageSection title="About">
      <PageRow label="Version">
        <span className="font-mono">{version ?? "unknown"}</span>
      </PageRow>
      <UpdatesRow />
      <PageRow
        label="Report a problem"
        hint={
          copied
            ? "Copied. Paste them into the form under Details from Vaultime."
            : `Copy the details of this ${DEVICE} first and paste them into the form on GitHub. They name no games, folders or accounts.`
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
        </span>
      </PageRow>
      {!PHONE && (
        <PageRow label="Logs" hint="What Vaultime did, for a report. They name games and folders, so look through them before you share them.">
          <Button
            variant="outline"
            size="sm"
            onClick={() => api.openLogFolder().catch((error) => onError(describeError(error)))}
          >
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
            <Sparkles className="size-3.5" />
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
