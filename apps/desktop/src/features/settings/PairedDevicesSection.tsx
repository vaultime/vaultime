// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useState } from "react";
import {
  GitMerge,
  KeyRound,
  Link2,
  Loader2,
  QrCode,
  RefreshCw,
  ScanLine,
} from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import type { HomeNetwork } from "@/features/cloud/cloud-store";
import { NearbyNotice } from "@/features/cloud/HomeNetworkNotice";
import { useLibrary } from "@/features/library/library-context";
import { AddDeviceDialog } from "@/features/settings/AddDeviceDialog";
import { MergeDialog } from "@/features/settings/MergeDialog";
import { syncPaired } from "@/features/settings/paired-sync";
import { PairWithDialog } from "@/features/settings/PairWithDialog";
import { PAIRING_CHANGED_EVENT } from "@/lib/constants";
import { pairedHint, pairedName, WAITING } from "@/lib/pairing";
import { ANY_DEVICE, DEVICE, listen, PHONE } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { MergePreview, PairedDevice, PairedSync } from "@/lib/types";
import { usePageVisible } from "@/lib/use-page-visible";
import { describeError } from "@/lib/utils";
import { plural } from "@/lib/words";

/** What one sync brought, in a sentence. */
function syncedText(
  device: PairedDevice,
  synced: PairedSync,
  done = "Synced",
): string {
  const name = pairedName(device);
  const merged = synced.merged;
  if (!merged) return `${done} with ${name}. It had nothing new.`;
  if (merged.outcome === "merged") {
    const sessions = merged.sessions_added + merged.sessions_grown;
    return sessions > 0
      ? `${done} with ${name} and merged ${plural(sessions, "session")}.`
      : `${done} with ${name}. It had nothing new.`;
  }
  return `${done} with ${name}. ${merged.outcome === "error" ? "Its backup did not merge yet." : WAITING[merged.outcome]}`;
}

/**
 * Devices at home: the devices this one paired with over the network at
 * home, pairing new ones, syncing with a computer and merging what waits.
 * A PC shows the code others pair with, a phone and another PC take it.
 */
export function PairedDevicesSection() {
  const { sessions, refresh } = useLibrary();
  const [devices, setDevices] = useState<PairedDevice[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [joining, setJoining] = useState(false);
  const [pending, setPending] = useState<{
    deviceId: string;
    preview: MergePreview;
  } | null>(null);
  // Whether Android keeps a phone from the computers it paired with, which
  // only a timeout would show otherwise. Once refused, its settings help.
  const [nearby, setNearby] = useState<HomeNetwork | null>(null);
  const visible = usePageVisible();
  const syncsWithHost = PHONE && devices.some((device) => device.role === "host");

  const reload = useCallback(
    () =>
      api
        .pairingDevices()
        .then(setDevices)
        .catch((readError: unknown) => setError(describeError(readError))),
    [],
  );

  // Read again each time the page comes back, as from Android's settings.
  useEffect(() => {
    if (!syncsWithHost || !visible) return;
    let cancelled = false;
    api.mayReachHome().then(
      (allowed) => !cancelled && setNearby((current) => (allowed ? null : (current ?? "ask"))),
      (readError: unknown) =>
        !cancelled && setError(`Vaultime could not tell whether Android lets it reach your computer: ${describeError(readError)}`),
    );
    return () => {
      cancelled = true;
    };
  }, [syncsWithHost, visible, devices]);

  async function allowNearby() {
    if (!(await api.allowHome())) {
      setNearby("refused");
      return;
    }
    setNearby(null);
    await syncPaired();
    await reload();
  }

  // A merge changes the sessions, and with them the rows.
  useEffect(() => {
    void reload();
  }, [sessions, reload]);

  // So does every sync the core runs by itself, one that brought nothing
  // or failed too, here and on the devices that dial this one.
  useEffect(() => {
    const stop = listen(PAIRING_CHANGED_EVENT, () => void reload());
    return () => {
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, [reload]);

  async function run(key: string, task: () => Promise<void>) {
    try {
      setBusy(key);
      setError(null);
      setMessage(null);
      await task();
    } catch (stepError) {
      setError(describeError(stepError));
    } finally {
      setBusy(null);
      void reload();
    }
  }

  const sync = (device: PairedDevice, paired = false) =>
    run(`sync:${device.device_id}`, async () => {
      // Paired either way, also when the first sync fails.
      if (paired) setMessage(`Paired with ${pairedName(device)}.`);
      setMessage(
        syncedText(
          device,
          await api.pairingSync(device.device_id),
          paired ? "Paired and synced" : "Synced",
        ),
      );
      refresh().catch(() => {});
    });

  const unlock = () =>
    run("unlock", async () => {
      await api.pairingUnlock();
      setMessage(
        `Vaultime holds this ${DEVICE}'s pairing key until it closes, so syncs work again.`,
      );
    });

  const remove = (device: PairedDevice) =>
    run(`remove:${device.device_id}`, async () => {
      const name = pairedName(device);
      const heard = await api.pairingRemove(device.device_id, device.role);
      const ends = heard
        ? `${name} is no longer paired with this ${DEVICE}, on either side.`
        : device.role === "guest"
          ? `${name} hears on its next sync that this ${DEVICE} removed it, and the pairing ends there too.`
          : `Vaultime tells ${name} the next time it reaches it, and the pairing ends there too.`;
      setMessage(`${ends} Its play that came in stays.`);
    });

  const forget = (device: PairedDevice) =>
    run(`forget:${device.device_id}`, async () => {
      await api.pairingForget(device.device_id, device.role);
      const still =
        device.removed === "here" ? ` If it still lists this ${DEVICE}, remove it there too.` : "";
      setMessage(`Vaultime forgot ${pairedName(device)}. Its play that came in stays.${still}`);
    });

  const merge = (device: PairedDevice) =>
    run(`merge:${device.device_id}`, async () => {
      setPending({
        deviceId: device.device_id,
        preview: await api.pairingPreviewMerge(device.device_id),
      });
    });

  return (
    <PageSection
      title="Devices at home"
      description={
        PHONE
          ? "Sync this device with your computer over your network at home, without a server. On the computer, open Settings in Vaultime, choose Add a device, then scan the code it shows."
          : `Pair a phone or another ${ANY_DEVICE} over your network at home. Paired devices hand each other their play directly, without a server.`
      }
    >
      {syncsWithHost && nearby && (
        <NearbyNotice state={nearby} what="your computer at home" onAllow={allowNearby} className="mb-4" />
      )}
      {devices.map((device) => {
        const key = `${device.role}:${device.device_id}`;
        return (
          <PageRow
            key={key}
            label={pairedName(device)}
            hint={pairedHint(device)}
          >
            <span className="flex flex-wrap justify-end gap-2">
              {device.locked && (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void unlock()}
                >
                  <KeyRound className="size-3.5" />
                  {busy === "unlock" ? "Unlocking…" : "Unlock"}
                </Button>
              )}
              {device.waiting && !device.removed && (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void merge(device)}
                >
                  <GitMerge className="size-3.5" />
                  {busy === `merge:${device.device_id}` ? "Reading…" : "Merge"}
                </Button>
              )}
              {device.role === "host" && !device.removed && (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void sync(device)}
                >
                  {busy === `sync:${device.device_id}` ? (
                    <Loader2 className="size-3.5 animate-spin" />
                  ) : (
                    <RefreshCw className="size-3.5" />
                  )}
                  Sync now
                </Button>
              )}
              {device.removed ? (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void forget(device)}
                >
                  {device.removed === "here" ? "Forget now" : "Forget"}
                </Button>
              ) : (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void remove(device)}
                >
                  {busy === `remove:${device.device_id}` ? "Removing…" : "Remove"}
                </Button>
              )}
            </span>
          </PageRow>
        );
      })}
      <div className="mt-4 flex flex-wrap gap-2">
        {PHONE ? (
          <Button onClick={() => setJoining(true)}>
            <ScanLine className="size-4" />
            Scan a code
          </Button>
        ) : (
          <>
            <Button onClick={() => setAdding(true)}>
              <QrCode className="size-4" />
              Add a device
            </Button>
            <Button variant="outline" onClick={() => setJoining(true)}>
              <Link2 className="size-4" />
              Pair with another {ANY_DEVICE}
            </Button>
          </>
        )}
      </div>
      {message && <Notice className="mt-5">{message}</Notice>}
      {error && (
        <Notice tone="warning" className="mt-5">
          {error}
        </Notice>
      )}
      {!PHONE && (
        <AddDeviceDialog
          open={adding}
          onOpenChange={setAdding}
          onPaired={(name) => {
            setMessage(
              `${name || "The device"} is paired with this ${DEVICE}.`,
            );
            void reload();
          }}
        />
      )}
      <PairWithDialog
        open={joining}
        onOpenChange={setJoining}
        onPaired={(device, cancelled) => {
          setJoining(false);
          // A pairing the player cancelled shows as its row, without a sync.
          if (cancelled) void reload();
          else void sync(device, true);
        }}
      />
      {pending && (
        <MergeDialog
          preview={pending.preview}
          readAgain={(trustNewKeys) =>
            api.pairingPreviewMerge(pending.deviceId, trustNewKeys)
          }
          mergeWith={(choices, trustNewKeys) =>
            api.pairingMerge(pending.deviceId, choices, trustNewKeys)
          }
          onClose={() => {
            void api
              .pairingDiscardMerge(pending.deviceId)
              .catch((discardError) => setError(`The staged backup could not be cleared away: ${describeError(discardError)}`));
            setPending(null);
          }}
          onMerged={(done) => {
            setPending(null);
            setMessage(done);
            void reload();
            refresh().catch(() => {});
          }}
        />
      )}
    </PageSection>
  );
}
