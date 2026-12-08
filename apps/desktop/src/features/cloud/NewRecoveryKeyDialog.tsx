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

/** Asks for the current password, which the server checks, before the recovery key changes. */
export function NewRecoveryKeyDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>New recovery key</DialogTitle>
          <DialogDescription>
            The recovery key you saved stops working, and Vaultime shows the new one once. Enter your password to go on.
          </DialogDescription>
        </DialogHeader>
        {/* The content unmounts when the dialog closes, so every opening starts empty. */}
        <NewRecoveryKeyForm onCancel={() => onOpenChange(false)} onMade={() => onOpenChange(false)} />
      </DialogContent>
    </Dialog>
  );
}

function NewRecoveryKeyForm({ onCancel, onMade }: { onCancel: () => void; onMade: () => void }) {
  const { newRecoveryKey } = useCloudSession();
  const [password, setPassword] = useState("");
  const form = useCheckedForm({
    "cloud-recovery-password": enteredPasswordProblem(password, "password"),
  });

  return (
    <form
      className="grid gap-4"
      onSubmit={(event) =>
        form.submit(event, async () => {
          await newRecoveryKey(password);
          onMade();
        })
      }
    >
      <Field id="cloud-recovery-password" label="Password" problem={form.problem("cloud-recovery-password")}>
        <PasswordInput
          id="cloud-recovery-password"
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
        <Button type="submit" disabled={form.busy}>
          {form.busy && <Loader2 className="size-4 animate-spin" />}
          {form.busy ? "Making" : "Make a new key"}
        </Button>
      </DialogFooter>
    </form>
  );
}
