// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Dialog, DialogContent } from "@/components/ui/dialog";
import { RecoveryKeyContent } from "@/features/cloud/RecoveryKeyDialog";

/**
 * A new recovery key of the sync folder, shown this once. It closes only
 * once the player says they keep it, as no one can show it again. The
 * section keeps the window out of shared screens while it shows, or the key
 * stays hidden until the player shows it anyway, as `exposed` says why.
 */
export function FolderRecoveryKeyDialog({
  recoveryKey,
  replaced = false,
  exposed,
  onDone,
}: {
  recoveryKey: string | null;
  replaced?: boolean;
  exposed: string | null;
  onDone: () => void;
}) {
  return (
    <Dialog open={recoveryKey !== null}>
      <DialogContent closable={false}>
        {recoveryKey && (
          <RecoveryKeyContent
            key={recoveryKey}
            kind="sync-folder"
            recoveryKey={recoveryKey}
            replaced={replaced}
            exposed={exposed}
            onDone={onDone}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}
