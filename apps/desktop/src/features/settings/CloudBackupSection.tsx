// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Link } from "react-router";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Switch } from "@/components/ui/switch";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useSettings } from "@/features/settings/settings-context";
import { SETTINGS } from "@/lib/settings";
import { describeError } from "@/lib/utils";
import { DEVICE } from "@/lib/platform";

/** Whether this PC uses cloud backup, which brings the Cloud page into the menu. */
export function CloudBackupSection({ onError }: { onError: (message: string | null) => void }) {
  const { enabled, account, oldAccount } = useCloudSession();
  const { save } = useSettings();
  // An account of 0.7 waiting to move keeps the Cloud page, where it moves.
  const signedIn = account !== null || oldAccount !== null;

  async function change(next: boolean) {
    try {
      onError(null);
      await save(SETTINGS.cloudBackup, next);
    } catch (saveError) {
      onError(describeError(saveError));
    }
  }

  return (
    <PageSection title="Cloud backup" description="Encrypted backups on a Vaultime server you or a friend run.">
      <PageRow
        label="Use cloud backup"
        htmlFor="use-cloud-backup"
        hint={
          signedIn ? (
            <>
              This {DEVICE} is signed in. Sign out on the{" "}
              <Link to="/cloud" className="underline underline-offset-2 hover:text-soft">
                Cloud page
              </Link>{" "}
              to turn it off.
            </>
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
    </PageSection>
  );
}
