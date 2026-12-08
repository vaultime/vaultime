// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { DEVICE_NAME_MAX_CHARS, LEDGER_KEY_CHANGED_EVENT } from "@/lib/constants";
import { ledgerSentence } from "@/lib/sentences";
import * as api from "@/lib/tauri";
import { formatCalendarDay } from "@/lib/time";
import type { LedgerKeyState, ThisPc } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import { ANY_DEVICE, DEVICE, listen } from "@/lib/platform";

/** Where the key of this device's ledger stands, in a sentence, none while all is well. */
function keySentence(state: LedgerKeyState): string | null {
  switch (state) {
    case "waiting":
      return `This ${DEVICE}'s credential store is locked, so its ledger signs the play recorded since once it opens. Until then nothing goes to your other devices or the cloud.`;
    case "unkept":
      return `The credential store did not take this ${DEVICE}'s new key yet, so its play stays here until it does.`;
    case "in_file":
      return `No credential store answered, so this ${DEVICE} keeps its key in a file next to its data until one does.`;
    case "ready":
      return null;
  }
}

/** The name of this PC and what its ledger vouches for. */
export function ThisPcSection({ onError }: { onError: (message: string | null) => void }) {
  const [pc, setPc] = useState<ThisPc | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  // Offered once Unlock did not open the store, for a store that lost the key or no longer opens.
  const [stillLocked, setStillLocked] = useState(false);
  const { account, describeDevice } = useCloudSession();

  useEffect(() => {
    let cancelled = false;
    const load = () =>
      api
        .getThisPc()
        .then((next) => {
          if (cancelled) return;
          setPc(next);
          setName((typed) => typed || next.name);
        })
        .catch((error) => onError(describeError(error)));
    void load();
    // The key may read by itself, as when another program unlocked the store.
    const stop = listen(LEDGER_KEY_CHANGED_EVENT, () => void load());
    return () => {
      cancelled = true;
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, [onError]);

  async function readKey(step: () => Promise<ThisPc>) {
    setBusy(true);
    onError(null);
    try {
      const next = await step();
      setPc(next);
      setStillLocked(next.key === "waiting");
    } catch (error) {
      setStillLocked(true);
      onError(describeError(error));
    } finally {
      setBusy(false);
    }
  }

  async function saveName() {
    if (!pc) return;
    if (name.trim() === "" || name.trim() === pc.name) {
      setName(pc.name);
      return;
    }
    try {
      const next = await api.renameThisPc(name);
      setPc(next);
      setName(next.name);
      // The cloud server keeps the name sealed, so it gets the new one.
      if (account) describeDevice().catch(logFailure("sending this PC's new name to the cloud server"));
    } catch (error) {
      onError(describeError(error));
    }
  }

  if (!pc) return null;
  const sound = !pc.ledger.broken && pc.ledger.missing_sessions === 0;
  const keyHint = keySentence(pc.key);
  return (
    <PageSection title={`This ${DEVICE}`} description="Helps you notice sessions changed or removed outside Vaultime.">
      <PageRow label="Name" htmlFor="pc-name" hint={`How this ${DEVICE} shows up on your other ${ANY_DEVICE}s.`} field>
        <Input
          id="pc-name"
          className="w-56 @max-[28em]:w-full"
          value={name}
          maxLength={DEVICE_NAME_MAX_CHARS}
          onChange={(event) => setName(event.target.value)}
          onBlur={() => void saveName()}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
      </PageRow>
      <PageRow
        label="Ledger"
        hint={`${ledgerSentence(pc.ledger)}${pc.ledger.began_at ? ` Kept since ${formatCalendarDay(pc.ledger.began_at)}.` : ""}`}
      >
        <span className="flex items-center gap-2">
          <span className={sound ? "size-2 rounded-full bg-accent" : "size-2 rounded-full bg-amber"} />
          <span className="text-soft">{pc.ledger.broken ? "Changed" : sound ? "In order" : "Sessions missing"}</span>
        </span>
      </PageRow>
      {pc.copied_from && (
        <PageRow
          label="Started from a copy"
          hint={`This ${DEVICE} started from a copy of ${pc.copied_from}'s data folder and goes on as a ${DEVICE} of its own. ${pc.copied_from}'s play stays ${pc.copied_from}'s.`}
        />
      )}
      {keyHint && (
        <PageRow
          label="Key"
          hint={
            stillLocked
              ? `${keyHint} If the store lost the key or no longer opens, sign with a new key. Your other devices then ask you once to confirm it.`
              : keyHint
          }
        >
          {(pc.key === "waiting" || pc.key === "unkept") && (
            <span className="flex flex-wrap justify-end gap-2">
              <Button variant="outline" size="sm" disabled={busy} onClick={() => void readKey(api.unlockLedgerKey)}>
                Unlock
              </Button>
              {stillLocked && pc.key === "waiting" && (
                <Button variant="outline" size="sm" disabled={busy} onClick={() => void readKey(api.signWithNewKey)}>
                  Sign with a new key
                </Button>
              )}
            </span>
          )}
        </PageRow>
      )}
    </PageSection>
  );
}
