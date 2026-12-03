// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Notice, PageRow } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { PasswordInput } from "@/components/ui/password-input";
import { Switch } from "@/components/ui/switch";
import { useCheckedForm } from "@/features/cloud/checked-form";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { PASSWORD_HINT, enteredPasswordProblem, newPasswordProblem, repeatProblem } from "@/features/cloud/credentials";
import { ANY_DEVICE } from "@/lib/platform";

export function ChangePasswordDialog({
  open,
  onOpenChange,
  onChanged,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** With whether the other devices were signed out. */
  onChanged: (signedOutOthers: boolean) => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>Change password</DialogTitle>
          <DialogDescription>
            Your backups stay as they are. The new password opens them on every {ANY_DEVICE} that signs in with it.
          </DialogDescription>
        </DialogHeader>
        {/* The content unmounts when the dialog closes, so every opening starts empty. */}
        <ChangePasswordForm
          onCancel={() => onOpenChange(false)}
          onChanged={(signedOutOthers) => {
            onOpenChange(false);
            onChanged(signedOutOthers);
          }}
        />
      </DialogContent>
    </Dialog>
  );
}

function ChangePasswordForm({
  onCancel,
  onChanged,
}: {
  onCancel: () => void;
  onChanged: (signedOutOthers: boolean) => void;
}) {
  const { changePassword } = useCloudSession();
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [newPasswordAgain, setNewPasswordAgain] = useState("");
  // On by default, as a password usually changes because the old one got out.
  const [signOutOthers, setSignOutOthers] = useState(true);
  const form = useCheckedForm({
    "cloud-current-password": enteredPasswordProblem(currentPassword, "current password"),
    "cloud-new-password": newPasswordProblem(newPassword),
    "cloud-new-password-confirm": repeatProblem(newPassword, newPasswordAgain, "new password"),
  });

  return (
    <form
      className="grid gap-4"
      onSubmit={(event) =>
        form.submit(event, async () => {
          await changePassword(currentPassword, newPassword, signOutOthers);
          onChanged(signOutOthers);
        })
      }
    >
      <Field id="cloud-current-password" label="Current password" problem={form.problem("cloud-current-password")}>
        <PasswordInput
          id="cloud-current-password"
          autoComplete="current-password"
          value={currentPassword}
          onChange={(event) => setCurrentPassword(event.target.value)}
        />
      </Field>
      <Field
        id="cloud-new-password"
        label="New password"
        hint={PASSWORD_HINT}
        problem={form.problem("cloud-new-password")}
      >
        <PasswordInput
          id="cloud-new-password"
          autoComplete="new-password"
          value={newPassword}
          onChange={(event) => setNewPassword(event.target.value)}
        />
      </Field>
      <Field id="cloud-new-password-confirm" label="New password again" problem={form.problem("cloud-new-password-confirm")}>
        <PasswordInput
          id="cloud-new-password-confirm"
          autoComplete="new-password"
          value={newPasswordAgain}
          onChange={(event) => setNewPasswordAgain(event.target.value)}
        />
      </Field>
      <PageRow
        label={`Sign out my other ${ANY_DEVICE}s`}
        htmlFor="cloud-sign-out-others"
        hint="They sign in again with the new password."
      >
        <Switch id="cloud-sign-out-others" checked={signOutOthers} onCheckedChange={setSignOutOthers} />
      </PageRow>

      {form.error && <Notice tone="warning">{form.error}</Notice>}

      <DialogFooter>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" disabled={form.busy}>
          {form.busy && <Loader2 className="size-4 animate-spin" />}
          {/* The title names the password, so the button fits a phone at its largest text. */}
          {form.busy ? "Changing" : "Change"}
        </Button>
      </DialogFooter>
    </form>
  );
}
