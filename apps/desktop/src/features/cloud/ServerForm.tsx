// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useState } from "react";
import { ExternalLink, Loader2, Server, ShieldCheck } from "lucide-react";
import { Notice, PageRow } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { useCheckedForm } from "@/features/cloud/checked-form";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useSettings } from "@/features/settings/settings-context";
import { VAULTIME_URL } from "@/lib/constants";
import { PHONE, openUrl } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import { logFailure } from "@/lib/utils";
import { formatServerAddress } from "./backups";
import { HomeNetworkNotice } from "./HomeNetworkNotice";

/** The page of the documentation on setting up a server. */
const OWN_SERVER_DOCS = `${VAULTIME_URL}/docs/own-server/`;

/**
 * What a certificate that changed since it was trusted says. A phone that joined by a code trusts
 * the one certificate the computer saw, also one an authority of the player's issued, and only a
 * new code brings the one that authority renews it with.
 */
const CHANGED_CERTIFICATE = PHONE
  ? "The certificate of this server changed since you trusted it, as when its certificate folder was reset or an authority your computer trusts gave it a new one. Trust the new one only if this fingerprint is the one your server shows in its log. Else scan a new code from your computer."
  : "The certificate of this server changed since you trusted it, which happens only when its certificate folder was reset. Trust the new one only if this fingerprint is the one your server shows in its log.";

/** Picks the server to sign in to, the one of the last sign-in to begin with. */
export function ServerForm() {
  const { server, forgetServer } = useCloudSession();
  const saved = useSettings().get(SETTINGS.cloudServer) ?? "";

  if (server) {
    return (
      <PageRow
        label="Server"
        hint={
          !server.signups_open
            ? "It takes no new accounts. Sign in with one you have there."
            : server.signup_code_required
              ? "It takes new accounts with a sign-up code."
              : "It takes new accounts."
        }
      >
        <div className="flex items-center gap-3">
          <span className="font-mono text-sm">{formatServerAddress(server.address)}</span>
          <Button variant="ghost" size="sm" onClick={forgetServer}>
            Change
          </Button>
        </div>
      </PageRow>
    );
  }
  // Starts again once the settings are read, with the saved address.
  return <AddressForm key={saved} saved={saved} />;
}

function AddressForm({ saved }: { saved: string }) {
  const { connectServer, reconnectServer, homeNetwork, untrusted, trustServer } = useCloudSession();
  const [address, setAddress] = useState(saved);
  const form = useCheckedForm({ "cloud-server": address.trim() ? null : "Enter the address of the server." });
  // The certificate belongs to the address that showed it, not one typed since.
  const refused = untrusted?.address === address.trim() ? untrusted : null;

  // The server of the last sign-in comes back by itself. When it does not
  // answer, Connect says why.
  const reconnect = useEffectEvent(reconnectServer);
  useEffect(() => {
    reconnect();
  }, []);

  return (
    <form
      className="grid max-w-[520px] gap-4"
      onSubmit={(event) =>
        form.submit(event, async () => {
          await connectServer(address.trim());
        })
      }
    >
      <Field
        id="cloud-server"
        label="Server address"
        hint="Such as vaultime.example.com. Vaultime reaches it over https."
        problem={form.problem("cloud-server")}
      >
        <Input
          id="cloud-server"
          className="font-mono"
          autoComplete="url"
          spellCheck={false}
          placeholder="vaultime.example.com"
          value={address}
          onChange={(event) => setAddress(event.target.value)}
        />
      </Field>
      {/* Connect asks for the network at home itself, so only a refusal shows. */}
      {homeNetwork === "refused" ? (
        <HomeNetworkNotice />
      ) : refused ? (
        <Notice tone="warning">
          <span>
            {refused.changed
              ? CHANGED_CERTIFICATE
              : "This server answers with a certificate of its own. Trust it only if this fingerprint is the one your server shows in its log."}
            <span className="mt-2 block font-mono text-meta text-text [overflow-wrap:anywhere]">{refused.fingerprint}</span>
          </span>
          <Button
            type="button"
            size="sm"
            disabled={form.busy}
            onClick={(event) => form.submit(event, trustServer)}
          >
            <ShieldCheck className="size-3.5" />
            Trust this certificate
          </Button>
        </Notice>
      ) : (
        form.error && <Notice tone="warning">{form.error}</Notice>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={form.busy}>
          {form.busy ? <Loader2 className="size-4 animate-spin" /> : <Server className="size-4" />}
          {form.busy ? "Connecting" : "Connect"}
        </Button>
        <Button type="button" variant="ghost" onClick={() => openUrl(OWN_SERVER_DOCS).catch(logFailure("opening the server guide"))}>
          <ExternalLink className="size-3.5" />
          Set up a server
        </Button>
      </div>
    </form>
  );
}
