// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Notice } from "@/components/layout/Page";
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
import { useCheckedForm } from "@/features/cloud/checked-form";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { enteredPasswordProblem } from "@/features/cloud/credentials";
import { ANY_DEVICE } from "@/lib/platform";

/** Asks for the current password, which the server checks, before the account goes with its backups. */
export function DeleteAccountDialog({
  open,
  onOpenChange,
  onDeleted,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted: () => void;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>Delete your account?</DialogTitle>
          <DialogDescription>
            The server deletes the account with every backup on it for good, and every {ANY_DEVICE} signed in to it
            signs out. The libraries and the local backups on your {ANY_DEVICE}s stay. Enter your password to go on.
          </DialogDescription>
        </DialogHeader>
        {/* The content unmounts when the dialog closes, so every opening starts empty. */}
        <DeleteAccountForm
          onCancel={() => onOpenChange(false)}
          onDeleted={() => {
            onOpenChange(false);
            onDeleted();
          }}
        />
      </DialogContent>
    </Dialog>
  );
}

function DeleteAccountForm({ onCancel, onDeleted }: { onCancel: () => void; onDeleted: () => void }) {
  const { deleteAccount } = useCloudSession();
  const [password, setPassword] = useState("");
  const form = useCheckedForm({
    "cloud-delete-password": enteredPasswordProblem(password, "password"),
  });

  return (
    <form
      className="grid gap-4"
      onSubmit={(event) =>
        form.submit(event, async () => {
          await deleteAccount(password);
          onDeleted();
        })
      }
    >
      <Field id="cloud-delete-password" label="Password" problem={form.problem("cloud-delete-password")}>
        <PasswordInput
          id="cloud-delete-password"
          autoComplete="current-password"
          value={password}
          onChange={(event) => setPassword(event.target.value)}
        />
      </Field>

      {form.error && <Notice tone="warning">{form.error}</Notice>}

      <DialogFooter>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" variant="destructive" disabled={form.busy}>
          {form.busy && <Loader2 className="size-4 animate-spin" />}
          {form.busy ? "Deleting" : "Delete account"}
        </Button>
      </DialogFooter>
    </form>
  );
}
