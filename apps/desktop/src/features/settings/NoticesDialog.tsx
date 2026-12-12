// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { PHONE } from "@/lib/platform";
import { androidNotices } from "@/lib/tauri";

/** Written by `scripts/third-party-notices.mjs` before every Tauri build. */
const NOTICES_PATH = "/third-party-notices.txt";

/**
 * The notices of this build. A phone takes those its Gradle build wrote,
 * which add the Android libraries it packs, as the pages were built before.
 */
function readNotices(): Promise<string> {
  if (PHONE) return androidNotices();
  return fetch(NOTICES_PATH).then((response) =>
    response.ok ? response.text() : Promise.reject(new Error(String(response.status))),
  );
}

/** The notices of the fonts and libraries Vaultime bundles, as its build wrote them. */
export function NoticesDialog({ onClose }: { onClose: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [missing, setMissing] = useState(false);

  useEffect(() => {
    let cancelled = false;
    readNotices()
      .then((notices) => {
        if (!cancelled) setText(notices);
      })
      .catch(() => {
        if (!cancelled) setMissing(true);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>Third-party notices</DialogTitle>
          <DialogDescription>
            Vaultime bundles these fonts and libraries, each under its own license.
          </DialogDescription>
        </DialogHeader>
        {missing ? (
          <p className="text-ui text-soft">This build carries no notices. The installers do.</p>
        ) : (
          <pre className="max-h-[60vh] overflow-auto font-mono text-fine leading-relaxed break-words whitespace-break-spaces text-soft">
            {text ?? "Reading…"}
          </pre>
        )}
      </DialogContent>
    </Dialog>
  );
}
