// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Loader2 } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { PhoneAppList } from "@/features/phone/PhoneAppList";
import { usePhoneApps } from "@/features/phone/use-phone-apps";
import { plural } from "@/lib/words";

/** Discover games on a phone: its apps to pick from, games first. */
export function PhoneGamesDialog({
  open,
  onOpenChange,
  onAdded,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onAdded: () => void;
}) {
  const phone = usePhoneApps(open);

  async function handleAdd() {
    if (await phone.add()) {
      onAdded();
      onOpenChange(false);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex flex-col sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Discover games</DialogTitle>
          <DialogDescription>
            Vaultime counts the apps you pick from Android&apos;s record of what was in front.
          </DialogDescription>
        </DialogHeader>
        {phone.error && <Notice tone="warning">{phone.error}</Notice>}
        <div className="min-h-28 flex-1 overflow-y-auto">
          <PhoneAppList apps={phone.apps ? phone.shown : null} picked={phone.picked} onToggle={phone.toggle} />
        </div>
        <label className="flex shrink-0 items-center gap-2 text-ui text-soft pointer-coarse:min-h-12">
          <input
            type="checkbox"
            checked={phone.everyApp}
            onChange={(event) => phone.setEveryApp(event.target.checked)}
            className="accent-accent"
          />
          Show every app, as many games do not call themselves one
        </label>
        <DialogFooter>
          <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>
          <Button onClick={() => void handleAdd()} disabled={phone.adding || phone.pickedCount === 0}>
            {phone.adding && <Loader2 className="size-4 animate-spin" />}
            {phone.adding ? "Adding" : `Add ${plural(phone.pickedCount, "game")}`}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
