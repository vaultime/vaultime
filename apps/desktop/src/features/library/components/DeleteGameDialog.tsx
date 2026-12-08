// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/layout/Page";
import { useLibrary } from "@/features/library/library-context";
import { linkedGoToo, linkedTo, programsOf } from "@/lib/links";
import * as api from "@/lib/tauri";
import { describeError } from "@/lib/utils";
import type { Game } from "@/lib/types";
import { DEVICE } from "@/lib/platform";

interface DeleteGameDialogProps {
  game: Game | null;
  onClose: () => void;
  onDeleted: () => void;
}

export function DeleteGameDialog({ game, onClose, onDeleted }: DeleteGameDialogProps) {
  const { links, thisDeviceId } = useLibrary();
  // Other installs here that count as it go with it, games of other PCs stay.
  const linked = game ? linkedTo(game.id, links, thisDeviceId) : { installs: [], elsewhere: [] };
  const programs = game ? programsOf(game, links, thisDeviceId) : [];
  const [deleting, setDeleting] = useState(false);
  const [ignoreProgram, setIgnoreProgram] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function close() {
    setError(null);
    setIgnoreProgram(false);
    onClose();
  }

  async function handleDelete() {
    if (!game) return;
    setDeleting(true);
    setError(null);
    // Ignored first, which can be done again, so a failure names the step
    // that failed and trying again finishes the job.
    let step = "ignore its program";
    try {
      // Every install of the game, as all of them go.
      if (ignoreProgram) {
        for (const program of programs) await api.ignoreProgram(program.path, program.title);
      }
      step = "delete the game";
      await api.deleteGame(game.id);
      onDeleted();
      close();
    } catch (e) {
      setError(`Could not ${step}: ${describeError(e)}`);
    } finally {
      setDeleting(false);
    }
  }

  return (
    <Dialog open={!!game} onOpenChange={(open) => !open && close()}>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>Delete this game?</DialogTitle>
          <DialogDescription>
            <strong className="font-medium text-text">{game?.title}</strong> and all of its sessions are
            removed from this {DEVICE}. {linkedGoToo(linked.installs.length, linked.elsewhere.length)} Backups you made earlier keep them.
          </DialogDescription>
        </DialogHeader>
        {programs.length > 0 && (
          <label className="flex cursor-pointer items-start gap-2.5 text-sm text-soft pointer-coarse:min-h-12">
            <input
              type="checkbox"
              checked={ignoreProgram}
              onChange={(event) => setIgnoreProgram(event.target.checked)}
              className="mt-0.5 accent-accent"
            />
            <span>
              {programs.length > 1
                ? "It is not a game. Never suggest the programs of its installs again and never track them."
                : "It is not a game. Never suggest its program again and never track it."}
            </span>
          </label>
        )}
        {error && <Notice tone="warning">{error}</Notice>}
        <DialogFooter>
          <Button variant="ghost" onClick={close}>
            Cancel
          </Button>
          <Button
            variant="destructive"
            onClick={handleDelete}
            disabled={deleting}
          >
            {deleting ? "Deleting" : "Delete game"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
