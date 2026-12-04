// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { ExternalLink } from "lucide-react";
import { Cover } from "@/components/media/Cover";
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
import { useLibrary } from "@/features/library/library-context";
import { VAULTIME_URL, WHATS_NEW_COVERS } from "@/lib/constants";
import { openUrl } from "@/lib/platform";
import { formatLongDate } from "@/lib/time";
import { logFailure } from "@/lib/utils";
import { FIXES_HEADING, type Release } from "@/lib/whats-new";

/** The changes of a release, under the covers of the games played last. */
export function WhatsNewDialog({ release, onClose }: { release: Release; onClose: () => void }) {
  const { visible } = useLibrary();
  const covers = visible
    .filter((summary) => summary.cover && summary.lastPlayedAt)
    .sort((a, b) => (b.lastPlayedAt ?? "").localeCompare(a.lastPlayedAt ?? ""))
    .slice(0, WHATS_NEW_COVERS);
  const fixes = release.groups.find((group) => group.heading === FIXES_HEADING)?.notes.length ?? 0;
  const groups = release.groups.filter((group) => group.heading !== FIXES_HEADING);

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent className="sm:max-w-xl">
        {covers.length > 0 && (
          // The covers stop short of the close button, and one that does not fit wraps out of sight.
          <div
            aria-hidden="true"
            className="-mx-6 -mt-6 flex h-32 flex-wrap gap-2 overflow-hidden pt-6 pr-14 pl-6 [mask-image:linear-gradient(to_bottom,black_35%,transparent)]"
          >
            {covers.map((summary) => (
              <Cover
                key={summary.game.id}
                title={summary.game.title}
                src={summary.cover}
                className="aspect-[3/4] w-[84px] shrink-0 p-2 text-fine"
              />
            ))}
          </div>
        )}
        <DialogHeader>
          <DialogTitle>What's new in Vaultime {release.version}</DialogTitle>
          <DialogDescription>
            {release.date ? `Out since ${formatLongDate(release.date)}.` : "The changes since the last release."}
          </DialogDescription>
        </DialogHeader>

        {/* It meets the footer, whose rule closes it. */}
        <div className="-mx-6 -mb-5 max-h-[min(24rem,calc(100dvh-20rem))] divide-y divide-rule overflow-y-auto border-t border-rule px-6">
          {groups.map((group) => (
            <section key={group.heading} aria-label={group.heading} className="py-4">
              <h3 className="label-small">{group.heading}</h3>
              <ul className="mt-2 flex flex-col gap-3">
                {group.notes.map((note) => (
                  // A path or a setting's name in a note may be wider than a phone at a large text.
                  <li key={`${note.title}${note.text}`} className="break-words">
                    {note.title && <p className="text-sm font-medium text-text">{note.title}</p>}
                    <p className="text-ui leading-relaxed text-soft">{note.text}</p>
                  </li>
                ))}
              </ul>
            </section>
          ))}
          {fixes > 0 && (
            <p className="py-4 text-ui text-soft">
              And {fixes === 1 ? "one fix" : `${fixes} fixes`}, listed in the full changelog.
            </p>
          )}
        </div>

        <DialogFooter>
          <Button
            variant="ghost"
            onClick={() => openUrl(`${VAULTIME_URL}/changelog.html`).catch(logFailure("opening the changelog"))}
          >
            <ExternalLink className="size-3.5" />
            Full changelog
          </Button>
          <DialogClose render={<Button />}>Close</DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
