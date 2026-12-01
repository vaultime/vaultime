// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import type { CloudDevice } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { platformName } from "@/lib/words";
import { formatTimestamp } from "./backups";
import { useCloudSession } from "./cloud-context";
import { DEVICE } from "@/lib/platform";

/** Every PC signed in to the account, and signing out the ones gone. */
export function RegisteredPcsSection({ onError }: { onError: (message: string | null) => void }) {
  const { account, listDevices, removeDevice } = useCloudSession();
  const [devices, setDevices] = useState<CloudDevice[] | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);

  // Read again for another account.
  const accountId = account?.account_id ?? null;
  useEffect(() => {
    let cancelled = false;
    listDevices()
      .then((listed) => {
        if (!cancelled) setDevices(listed);
      })
      .catch((error) => {
        if (!cancelled) onError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the provider makes its functions anew on every render
  }, [accountId]);

  async function remove(id: string) {
    onError(null);
    setRemoving(id);
    try {
      await removeDevice(id);
      setDevices((listed) => listed?.filter((each) => each.id !== id) ?? null);
    } catch (error) {
      onError(describeError(error));
    } finally {
      setRemoving(null);
    }
  }

  if (!devices || devices.length === 0) return null;
  return (
    <PageSection
      title={`Your ${DEVICE}s`}
      description={`Every ${DEVICE} signed in to this account. Removing one signs it out and frees its place, and its backups stay.`}
    >
      {devices.map((each) => (
        <PageRow
          key={each.id}
          label={each.this_device ? `${each.device_name}, this ${DEVICE}` : each.device_name}
          hint={`${platformName(each.platform)}, Vaultime ${each.app_version}, last seen ${formatTimestamp(each.last_seen_at)}.`}
        >
          {!each.this_device && (
            <Button variant="outline" size="sm" disabled={removing !== null} onClick={() => void remove(each.id)}>
              {removing === each.id ? "Removing…" : "Remove"}
            </Button>
          )}
        </PageRow>
      ))}
    </PageSection>
  );
}
