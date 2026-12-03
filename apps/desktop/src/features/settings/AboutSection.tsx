// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { ExternalLink, ScrollText, Sparkles } from "lucide-react";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useSettings } from "@/features/settings/settings-context";
import { NoticesDialog } from "@/features/settings/NoticesDialog";
import { UpdatesRow } from "@/features/settings/UpdatesRow";
import { WhatsNewDialog } from "@/features/updates/WhatsNewDialog";
import { COPYRIGHT_NOTICE, VAULTIME_URL } from "@/lib/constants";
import { openUrl } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import { logFailure } from "@/lib/utils";
import type { Release } from "@/lib/whats-new";

const LINKS = [
  { label: "Website", url: VAULTIME_URL },
  { label: "Changelog", url: `${VAULTIME_URL}/changelog.html` },
  { label: "Privacy policy", url: `${VAULTIME_URL}/privacy.html` },
];

/** The version, updates, the license and the links about Vaultime. */
export function AboutSection({
  version,
  release,
  showingWhatsNew,
  onShowWhatsNew,
}: {
  version: string | null;
  /** The changes of this version, once they are read. */
  release: Release | null;
  showingWhatsNew: boolean;
  onShowWhatsNew: (showing: boolean) => void;
}) {
  const { save } = useSettings();
  const [showingNotices, setShowingNotices] = useState(false);

  return (
    <PageSection title="About">
      <PageRow label="Version">
        <span className="font-mono">{version ?? "unknown"}</span>
      </PageRow>
      <UpdatesRow />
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
