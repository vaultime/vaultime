// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Smartphone } from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import type { CloudDevice } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { platformName } from "@/lib/words";
import { formatTimestamp } from "./backups";
import { useCloudSession } from "./cloud-context";
import { DEVICE, PHONE } from "@/lib/platform";
import { PhoneLinkDialog } from "./PhoneLinkDialog";

/**
 * Every device signed in to the account, and signing out the ones gone.
 * Hidden until the list is read. A list that fails is the page's to say, as
 * the server it asks fails the page's own lists too, and a removal that fails
 * says so here.
 */
export function RegisteredPcsSection({ onListError }: { onListError: (message: string) => void }) {
  const { account, homeNetwork, listDevices, removeDevice } = useCloudSession();
  const [devices, setDevices] = useState<CloudDevice[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  // Counts phones that joined, so the list is read again.
  const [joined, setJoined] = useState(0);

  // Read again for another account, and on a phone once its server at home is in reach.
  const accountId = account?.account_id ?? null;
  const reachable = homeNetwork === null;
  useEffect(() => {
    if (!reachable) return;
    let cancelled = false;
    listDevices()
      .then((listed) => {
        if (!cancelled) setDevices(listed);
      })
      .catch((listError) => {
        if (!cancelled) onListError(describeError(listError));
      });
    return () => {
      cancelled = true;
    };
  }, [accountId, reachable, joined, listDevices, onListError]);

  async function remove(id: string) {
    setError(null);
    setRemoving(id);
    try {
      await removeDevice(id);
      setDevices((listed) => listed?.filter((each) => each.id !== id) ?? null);
    } catch (removeError) {
      setError(describeError(removeError));
    } finally {
      setRemoving(null);
    }
  }

  if (!devices || devices.length === 0) return null;
  return (
    <PageSection
      title="Your devices"
      description="Every device signed in to this account. Removing one signs it out and frees its place, and its backups stay."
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
      {error && (
        <Notice tone="warning" className="mt-4">
          {error}
        </Notice>
      )}
      {!PHONE && (
        <>
          <Button variant="outline" size="sm" className="mt-4" onClick={() => setAdding(true)}>
            <Smartphone className="size-3.5" />
            Add a phone
          </Button>
          <PhoneLinkDialog open={adding} onOpenChange={setAdding} onJoined={() => setJoined((count) => count + 1)} />
        </>
      )}
    </PageSection>
  );
}
