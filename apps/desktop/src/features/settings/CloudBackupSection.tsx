// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Link } from "react-router";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Switch } from "@/components/ui/switch";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useSettings } from "@/features/settings/settings-context";
import { SETTINGS } from "@/lib/settings";
import { describeError } from "@/lib/utils";
import { DEVICE } from "@/lib/platform";

/** Whether this PC uses cloud backup, which brings the Cloud page into the menu. */
export function CloudBackupSection() {
  const { enabled, account, oldAccount, locked } = useCloudSession();
  const { save } = useSettings();
  const [error, setError] = useState<string | null>(null);
  // An account of 0.7 waiting to move keeps the Cloud page, where it moves.
  // A locked store may hide a sign-in, which only the Cloud page shows.
  const signedIn = account !== null || oldAccount !== null || locked;
  const cloudPage = (
    <Link to="/cloud" className="underline underline-offset-2 hover:text-soft">
      Cloud page
    </Link>
  );

  async function change(next: boolean) {
    try {
      setError(null);
      await save(SETTINGS.cloudBackup, next);
    } catch (saveError) {
      setError(describeError(saveError));
    }
  }

  return (
    <PageSection title="Cloud backup" description="Encrypted backups on a Vaultime server you or a friend run.">
      <PageRow
        label="Use cloud backup"
        htmlFor="use-cloud-backup"
        hint={
          account === null && oldAccount === null && locked ? (
            <>
              The credential store keeps the sign-in of this {DEVICE} locked. Unlock it on the {cloudPage} to turn
              cloud backup off.
            </>
          ) : signedIn ? (
            <>This {DEVICE} is signed in. Sign out on the {cloudPage} to turn it off.</>
          ) : enabled ? (
            "Connect and sign in on the Cloud page in the menu."
          ) : (
            "Adds the Cloud page to the menu."
          )
        }
      >
        <Switch
          id="use-cloud-backup"
          checked={enabled}
          disabled={signedIn}
          onCheckedChange={(checked) => void change(checked)}
        />
      </PageRow>
      {error && (
        <Notice tone="warning" className="mt-4">
          {error}
        </Notice>
      )}
    </PageSection>
  );
}
