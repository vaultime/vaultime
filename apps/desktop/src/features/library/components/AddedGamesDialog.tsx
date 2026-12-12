// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { PathText } from "@/components/layout/PathText";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { RadioGroup } from "@/components/ui/radio-group";
import { addedGamesText } from "@/lib/found-games";
import { compareTitles } from "@/lib/game-sort";
import { FOLDER_SCAN, launcherName, linkedGoToo } from "@/lib/links";
import { DEVICE } from "@/lib/platform";
import { radioTabIndex } from "@/lib/radio-group";
import * as api from "@/lib/tauri";
import type { AddedGame } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import { plural } from "@/lib/words";

/** What the player does with a game a look added. */
type Answer = "keep" | "same" | "remove";

/** Where an added game comes from, by the source the core reports. */
function sourceName(source: string): string {
  return source === FOLDER_SCAN ? "Folder" : (launcherName(source) ?? source);
}

/** The sessions removing a game takes along, as the core counted them with the list. */
function sessionsText(game: AddedGame): string {
  return game.sessions > 0 ? plural(game.sessions, "session") : "Not played yet";
}

/** Whether removing a game takes more than the game: sessions or other installs. */
function takesMore(game: AddedGame): boolean {
  return game.sessions > 0 || game.installs_going > 0;
}

/**
 * The games a look added to the library, once the window shows. Each stays
 * as a game of its own unless the player removes it, which goes through the
 * removal of any game and asks first where that takes sessions or other
 * installs along, as the core reported them with the list, or makes it
 * count as the library game it seems to be another install of. Closing
 * keeps them all.
 */
export function AddedGamesDialog({
  added,
  onClose,
  onChanged,
}: {
  added: AddedGame[] | null;
  onClose: () => void;
  /** The library changed, as a game went or counts as another one now. */
  onChanged: () => void;
}) {
  // The games while the dialog shows them, kept while it closes, so its rows stay.
  const [shown, setShown] = useState(added);
  if (added !== null && added !== shown) setShown(added);
  const [answers, setAnswers] = useState<Record<string, Answer>>({});
  const [confirming, setConfirming] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const doneButton = useRef<HTMLButtonElement>(null);
  const backButton = useRef<HTMLButtonElement>(null);

  // The question takes the place of the list, so the focus goes to the way back.
  useEffect(() => {
    if (confirming) backButton.current?.focus();
  }, [confirming]);

  const rows = [...(shown ?? [])].sort((a, b) => compareTitles(a.title, b.title));
  const answerOf = (game: AddedGame): Answer => answers[game.game_id] ?? "keep";
  const removals = rows.filter((game) => answerOf(game) === "remove");

  function finish() {
    setAnswers({});
    setConfirming(false);
    setError(null);
    onClose();
  }

  // Closing keeps every game, as each one stays unless the player says otherwise.
  function closeKeeping() {
    if (working) return;
    setWorking(true);
    api
      .keepAddedGames(rows.map((game) => game.game_id))
      .catch(logFailure("keeping the added games"))
      .finally(() => {
        setWorking(false);
        finish();
      });
  }

  async function apply() {
    setWorking(true);
    setError(null);
    // Each step can be done again, so a failure names it and Done finishes the job.
    let step = "";
    try {
      for (const game of rows) {
        if (answerOf(game) !== "same" || !game.same_game) continue;
        step = `make ${game.title} count as ${game.same_game.title}`;
        await api.linkAddedGame(game.game_id, game.same_game.game_id);
      }
      for (const game of removals) {
        step = `remove ${game.title}`;
        await api.deleteGame(game.game_id);
      }
      step = "keep the other games";
      await api.keepAddedGames(rows.map((game) => game.game_id));
      onChanged();
      finish();
    } catch (failure) {
      setConfirming(false);
      setError(`Could not ${step}: ${describeError(failure)}`);
    } finally {
      setWorking(false);
    }
  }

  function done() {
    if (removals.some(takesMore)) setConfirming(true);
    else void apply();
  }

  const one = removals.length === 1;

  return (
    <Dialog open={added !== null} onOpenChange={(open) => !open && closeKeeping()}>
      {/* Done keeps what the rows say, so Enter keeps them all as they start. */}
      <DialogContent
        grows
        initialFocus={(type) => (type !== "touch" ? doneButton.current : true)}
        className="flex flex-col sm:max-w-2xl"
      >
        {confirming ? (
          <DialogHeader>
            <DialogTitle>{one ? `Remove ${removals[0].title}?` : `Remove ${removals.length} games?`}</DialogTitle>
            <DialogDescription>
              {one
                ? `It and its sessions are removed from this ${DEVICE}.`
                : `They and their sessions are removed from this ${DEVICE}.`}{" "}
              Backups you made earlier keep them.
            </DialogDescription>
          </DialogHeader>
        ) : (
          <DialogHeader>
            <DialogTitle>Added to your library</DialogTitle>
            <DialogDescription>{addedGamesText(rows.length)}</DialogDescription>
          </DialogHeader>
        )}

        <div className="-mx-6 flex min-h-0 flex-col gap-5 overflow-y-auto px-6">
          {error && <Notice tone="warning">{error}</Notice>}
          {confirming ? (
            <ul className="border-y border-rule">
              {removals.map((game) => {
                const going = linkedGoToo(game.installs_going, game.linked_elsewhere);
                return (
                  <li key={game.game_id} className="border-b border-rule py-2.5 last:border-b-0">
                    <span className="flex items-baseline gap-2">
                      <span className="truncate text-sm text-text">{game.title}</span>
                      <span className="label-small ml-auto shrink-0 tabular-nums">{sessionsText(game)}</span>
                    </span>
                    {going && <span className="mt-1 block text-meta text-soft">{going}</span>}
                  </li>
                );
              })}
            </ul>
          ) : (
            <ul className="border-y border-rule">
              {rows.map((game) => {
                const answer = answerOf(game);
                const choices: { id: Answer; label: string }[] = [
                  { id: "keep", label: "Keep" },
                  ...(game.same_game ? [{ id: "same" as const, label: `Counts as ${game.same_game.title}` }] : []),
                  { id: "remove", label: "Remove" },
                ];
                return (
                  <li key={game.game_id} className="border-b border-rule py-2.5 last:border-b-0">
                    <span className="flex items-baseline gap-2">
                      <span className="truncate text-sm text-text">{game.title}</span>
                      <span className="label-small shrink-0">{sourceName(game.source)}</span>
                      <span className="label-small ml-auto shrink-0 tabular-nums">{sessionsText(game)}</span>
                    </span>
                    <PathText path={game.executable_path} className="block text-fine text-faint" />
                    <div
                      className="strip mt-2"
                      data-layout-allow="sideways-scroll -- the answers scroll as a strip where they do not fit"
                    >
                      <RadioGroup aria-label={`What to do with ${game.title}`} className="segmented">
                        {choices.map((choice, index) => (
                          <button
                            key={choice.id}
                            type="button"
                            role="radio"
                            aria-checked={answer === choice.id}
                            tabIndex={radioTabIndex(answer === choice.id, index, true)}
                            onClick={() => setAnswers((current) => ({ ...current, [game.game_id]: choice.id }))}
                            className="segment"
                          >
                            {choice.label}
                          </button>
                        ))}
                      </RadioGroup>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>

        <DialogFooter>
          {confirming ? (
            <>
              <Button ref={backButton} variant="ghost" onClick={() => setConfirming(false)} disabled={working}>
                Back
              </Button>
              <Button variant="destructive" onClick={() => void apply()} disabled={working}>
                {working && <Loader2 className="size-4 animate-spin" />}
                {one ? "Remove game" : `Remove ${plural(removals.length, "game")}`}
              </Button>
            </>
          ) : (
            <Button ref={doneButton} onClick={done} disabled={working}>
              {working && <Loader2 className="size-4 animate-spin" />}
              Done
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
