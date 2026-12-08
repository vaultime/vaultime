// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Loader2, LogOut } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { PasswordInput } from "@/components/ui/password-input";
import { useCheckedForm } from "@/features/cloud/checked-form";
import { useCloudSession } from "@/features/cloud/cloud-context";
import {
  PASSWORD_HINT,
  USERNAME_HINT,
  enteredPasswordProblem,
  enteredUsernameProblem,
  newPasswordProblem,
  repeatProblem,
  signupCodeProblem,
  usernameProblem,
} from "@/features/cloud/credentials";
import { ANY_DEVICE, DEVICE } from "@/lib/platform";
import type { OldAccount } from "@/lib/types";
import { describeError } from "@/lib/utils";

const FORM_CLASS = "grid max-w-[520px] gap-4";

/** A field for a username, which never takes spelling fixes or capitals by itself. */
function UsernameInput({ id, value, onChange }: { id: string; value: string; onChange: (value: string) => void }) {
  return (
    <Input
      id={id}
      autoComplete="username"
      autoCapitalize="none"
      spellCheck={false}
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  );
}

/** A new password and the same again. */
function NewPasswordFields({
  prefix,
  password,
  again,
  onPassword,
  onAgain,
  problem,
  hint = PASSWORD_HINT,
  label = "Password",
}: {
  prefix: string;
  password: string;
  again: string;
  onPassword: (value: string) => void;
  onAgain: (value: string) => void;
  /** The problems of the two fields. */
  problem: [string | null, string | null];
  hint?: string;
  label?: string;
}) {
  return (
    <>
      <Field id={`${prefix}-password`} label={label} hint={hint} problem={problem[0]}>
        <PasswordInput
          id={`${prefix}-password`}
          autoComplete="new-password"
          value={password}
          onChange={(event) => onPassword(event.target.value)}
        />
      </Field>
      <Field id={`${prefix}-password-confirm`} label={`${label} again`} problem={problem[1]}>
        <PasswordInput
          id={`${prefix}-password-confirm`}
          autoComplete="new-password"
          value={again}
          onChange={(event) => onAgain(event.target.value)}
        />
      </Field>
    </>
  );
}

function SubmitButton({ busy, label, busyLabel }: { busy: boolean; label: string; busyLabel: string }) {
  return (
    <div>
      <Button type="submit" disabled={busy}>
        {busy && <Loader2 className="size-4 animate-spin" />}
        {busy ? busyLabel : label}
      </Button>
    </div>
  );
}

export function SignInForm({ server, onDone }: { server: string; onDone: (message: string) => void }) {
  const { signIn } = useCloudSession();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const form = useCheckedForm({
    "cloud-login-username": enteredUsernameProblem(username),
    "cloud-login-password": enteredPasswordProblem(password),
  });

  return (
    <form
      className={FORM_CLASS}
      onSubmit={(event) =>
        form.submit(event, async () => {
          await signIn(server, username, password);
          onDone(`Signed in as ${username.trim()}.`);
        })
      }
    >
      <Field
        id="cloud-login-username"
        label="Username"
        hint="An account made before Vaultime 0.8 signs in with its email address."
        problem={form.problem("cloud-login-username")}
      >
        <UsernameInput id="cloud-login-username" value={username} onChange={setUsername} />
      </Field>
      <Field id="cloud-login-password" label="Password" problem={form.problem("cloud-login-password")}>
        <PasswordInput
          id="cloud-login-password"
          autoComplete="current-password"
          value={password}
          onChange={(event) => setPassword(event.target.value)}
        />
      </Field>
      {form.error && <Notice tone="warning">{form.error}</Notice>}
      <SubmitButton busy={form.busy} label="Sign in" busyLabel="Signing in" />
    </form>
  );
}

export function SignUpForm({
  server,
  codeRequired,
  onDone,
}: {
  server: string;
  codeRequired: boolean;
  onDone: (message: string) => void;
}) {
  const { signUp } = useCloudSession();
  const [code, setCode] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [passwordAgain, setPasswordAgain] = useState("");
  const form = useCheckedForm({
    "cloud-signup-code": codeRequired ? signupCodeProblem(code) : null,
    "cloud-signup-username": usernameProblem(username),
    "cloud-signup-password": newPasswordProblem(password),
    "cloud-signup-password-confirm": repeatProblem(password, passwordAgain, "password"),
  });

  return (
    <form
      className={FORM_CLASS}
      onSubmit={(event) =>
        form.submit(event, async () => {
          await signUp(server, username, password, codeRequired ? code.trim() : null);
          onDone(`Account ${username.trim()} created.`);
        })
      }
    >
      {codeRequired && (
        <Field
          id="cloud-signup-code"
          label="Sign-up code"
          hint="Ask whoever runs the server."
          problem={form.problem("cloud-signup-code")}
        >
          <Input
            id="cloud-signup-code"
            autoComplete="off"
            spellCheck={false}
            value={code}
            onChange={(event) => setCode(event.target.value)}
          />
        </Field>
      )}
      <Field id="cloud-signup-username" label="Username" hint={USERNAME_HINT} problem={form.problem("cloud-signup-username")}>
        <UsernameInput id="cloud-signup-username" value={username} onChange={setUsername} />
      </Field>
      <NewPasswordFields
        prefix="cloud-signup"
        password={password}
        again={passwordAgain}
        onPassword={setPassword}
        onAgain={setPasswordAgain}
        problem={[form.problem("cloud-signup-password"), form.problem("cloud-signup-password-confirm")]}
      />
      {form.error && <Notice tone="warning">{form.error}</Notice>}
      <SubmitButton busy={form.busy} label="Create account" busyLabel="Creating the account" />
    </form>
  );
}

/** A new password set with the recovery key, for a player who forgot theirs. */
export function RecoverForm({ server, onDone }: { server: string; onDone: (message: string) => void }) {
  const { recover } = useCloudSession();
  const [username, setUsername] = useState("");
  const [recoveryKey, setRecoveryKey] = useState("");
  const [password, setPassword] = useState("");
  const [passwordAgain, setPasswordAgain] = useState("");
  const form = useCheckedForm({
    "cloud-recover-username": enteredUsernameProblem(username),
    "cloud-recover-key": recoveryKey.trim() ? null : "Enter your recovery key.",
    "cloud-recover-password": newPasswordProblem(password),
    "cloud-recover-password-confirm": repeatProblem(password, passwordAgain, "new password"),
  });

  return (
    <form
      className={FORM_CLASS}
      onSubmit={(event) =>
        form.submit(event, async () => {
          await recover(server, username, recoveryKey, password);
          onDone(`New password set. Signed in as ${username.trim()}.`);
        })
      }
    >
      <Field id="cloud-recover-username" label="Username" problem={form.problem("cloud-recover-username")}>
        <UsernameInput id="cloud-recover-username" value={username} onChange={setUsername} />
      </Field>
      <Field
        id="cloud-recover-key"
        label="Recovery key"
        hint="The key Vaultime showed when you made the account, with or without the dashes."
        problem={form.problem("cloud-recover-key")}
      >
        <Input
          id="cloud-recover-key"
          autoComplete="off"
          autoCapitalize="characters"
          spellCheck={false}
          className="font-mono"
          value={recoveryKey}
          onChange={(event) => setRecoveryKey(event.target.value)}
        />
      </Field>
      <NewPasswordFields
        prefix="cloud-recover"
        label="New password"
        password={password}
        again={passwordAgain}
        onPassword={setPassword}
        onAgain={setPasswordAgain}
        problem={[form.problem("cloud-recover-password"), form.problem("cloud-recover-password-confirm")]}
      />
      {form.error && <Notice tone="warning">{form.error}</Notice>}
      <SubmitButton busy={form.busy} label="Set the new password" busyLabel="Setting the password" />
    </form>
  );
}

/**
 * The account an older Vaultime signed in to, moved with its old password,
 * which the server checks, and a new one. Its backup passphrase comes along
 * from this PC, else the player types it. Signing out instead forgets that
 * key, so it asks first.
 */
export function MoveAccountForm({ oldAccount, onDone }: { oldAccount: OldAccount; onDone: (message: string) => void }) {
  const { moveOldAccount, signOut } = useCloudSession();
  const [oldPassword, setOldPassword] = useState("");
  const [password, setPassword] = useState("");
  const [passwordAgain, setPasswordAgain] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [confirmingSignOut, setConfirmingSignOut] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const [signOutError, setSignOutError] = useState<string | null>(null);
  const form = useCheckedForm({
    "cloud-move-old-password": enteredPasswordProblem(oldPassword, "old password"),
    "cloud-move-password": newPasswordProblem(password),
    "cloud-move-password-confirm": repeatProblem(password, passwordAgain, "new password"),
  });

  return (
    <form
      className={FORM_CLASS}
      onSubmit={(event) =>
        form.submit(event, async () => {
          await moveOldAccount(oldPassword, password, passphrase.trim() || null);
          onDone(`Signed in as ${oldAccount.username}.`);
        })
      }
    >
      <Field
        id="cloud-move-old-password"
        label="Old password"
        hint="The one you signed in with on the older Vaultime."
        problem={form.problem("cloud-move-old-password")}
      >
        <PasswordInput
          id="cloud-move-old-password"
          autoComplete="current-password"
          value={oldPassword}
          onChange={(event) => setOldPassword(event.target.value)}
        />
      </Field>
      <NewPasswordFields
        prefix="cloud-move"
        label="New password"
        hint={`${PASSWORD_HINT} Your backup passphrase works too if it is that long.`}
        password={password}
        again={passwordAgain}
        onPassword={setPassword}
        onAgain={setPasswordAgain}
        problem={[form.problem("cloud-move-password"), form.problem("cloud-move-password-confirm")]}
      />
      {!oldAccount.has_backup_key && (
        <Field
          id="cloud-move-passphrase"
          label="Backup passphrase"
          hint="The one you chose in the older Vaultime, so your backups move along. Leave it empty if you made none."
        >
          <PasswordInput
            id="cloud-move-passphrase"
            autoComplete="off"
            value={passphrase}
            onChange={(event) => setPassphrase(event.target.value)}
          />
        </Field>
      )}
      {form.error && <Notice tone="warning">{form.error}</Notice>}
      <div className="flex flex-wrap items-center gap-2">
        <Button type="submit" disabled={form.busy || signingOut}>
          {form.busy && <Loader2 className="size-4 animate-spin" />}
          {form.busy ? "Moving the account" : "Move the account"}
        </Button>
        {!confirmingSignOut && (
          <Button type="button" variant="ghost" onClick={() => setConfirmingSignOut(true)} disabled={form.busy}>
            <LogOut className="size-4" />
            Sign out instead
          </Button>
        )}
      </div>
      {confirmingSignOut && (
        <Notice tone="warning">
          Signing out forgets the sign-in of the older Vaultime on this {DEVICE} and the key of your backup
          passphrase. The backups made with 0.7 can then move only from another {ANY_DEVICE} still signed in with it.
          <div className="flex flex-wrap gap-2">
            <Button type="button" size="sm" variant="outline" onClick={() => void signOutNow()} disabled={signingOut || form.busy}>
              {signingOut && <Loader2 className="size-3.5 animate-spin" />}
              Sign out
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={() => setConfirmingSignOut(false)} disabled={signingOut}>
              Keep it
            </Button>
          </div>
        </Notice>
      )}
      {signOutError && <Notice tone="warning">{signOutError}</Notice>}
    </form>
  );

  async function signOutNow() {
    setSigningOut(true);
    setSignOutError(null);
    try {
      await signOut();
      onDone("Signed out of cloud backup.");
    } catch (error) {
      setSignOutError(describeError(error));
      setSigningOut(false);
    }
  }
}
