// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef, useState } from "react";
import { Check, Loader2, Search } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { PathText } from "@/components/layout/PathText";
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
import { seenGamesChanged } from "@/features/library/use-seen-games";
import { MINUTE_MS, SECOND_MS, SEEN_RUNNING_MIN_MS } from "@/lib/constants";
import { foundGamesText, offeredPaths } from "@/lib/found-games";
import { compareTitles } from "@/lib/game-sort";
import { FOLDER_SCAN, launcherName, whereFrom } from "@/lib/links";
import { CAN } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { formatHoursMinutes } from "@/lib/time";
import type { DiscoveredGame, NewGames, SeenGame } from "@/lib/types";
import { cn, describeError, logFailure } from "@/lib/utils";
import { plural } from "@/lib/words";

/** Where a found game comes from, by the source the core reports. */
function sourceName(source: string): string {
  return source === FOLDER_SCAN ? "Folder" : (launcherName(source) ?? source);
}

/** Lowercase path with forward slashes and no trailing one, for comparing paths. */
function pathKey(path: string): string {
  return path.replaceAll("\\", "/").replace(/\/+$/, "").toLowerCase();
}

/** Games a look found and offers, by title. */
function foundResults(found: NewGames | null | undefined): DiscoveredGame[] {
  return [...(found?.games ?? [])].sort((a, b) => compareTitles(a.title, b.title));
}

/** The found games that start picked: all come from launchers, but not those that may be no game. */
function foundPicked(found: NewGames | null | undefined): Set<string> {
  const unpicked = new Set(found?.unpicked ?? []);
  return new Set(
    foundResults(found)
      .map((game) => game.executable_path)
      .filter((path) => !unpicked.has(path)),
  );
}

export function DiscoverGamesDialog({
  open,
  onOpenChange,
  onImported,
  found,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onImported: () => void;
  /** Games a look found and offers. The dialog opens with them instead of a scan. */
  found?: NewGames | null;
}) {
  const [scanning, setScanning] = useState(false);
  const [importing, setImporting] = useState(false);
  const [results, setResults] = useState<DiscoveredGame[]>(() => foundResults(found));
  const [selected, setSelected] = useState<Set<string>>(() => foundPicked(found));
  const [scanned, setScanned] = useState(Boolean(found));
  const scanButton = useRef<HTMLButtonElement>(null);
  // The found games while the dialog shows them, until a full scan. Kept
  // while the dialog closes, so its words stay.
  const [shownFound, setShownFound] = useState(found ?? null);
  const showingFound = shownFound !== null;
  // Games marked as another install of a library game that the player keeps as games of their own.
  const [apart, setApart] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  // Programs from the game folders that ran in front for a while, read each
  // time the dialog opens, and null until then, so nothing says none ran yet.
  const [seen, setSeen] = useState<SeenGame[] | null>(null);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    api
      .listSeenGames()
      .then((found) => {
        if (!cancelled) setSeen(found);
      })
      .catch(logFailure("reading the programs seen running"));
    return () => {
      cancelled = true;
    };
  }, [open]);

  // Start over every time the dialog opens, with the found games if there are
  // any. A scan or an import from before it closed goes on and shows.
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) {
      setResults(foundResults(found));
      setSelected(foundPicked(found));
      setScanned(Boolean(found));
      setShownFound(found ?? null);
      setApart(new Set());
      setError(null);
      setSeen(null);
    }
  }

  // One row for each program, whichever list came first. A launcher's row of
  // a program seen running wins, as it knows the launcher, also in the games
  // a look found and while a scan runs. A folder find of one gives
  // way to its row under Seen running, also when that list came after the scan.
  const launcherKnows = new Set(
    [...(found?.games ?? []), ...results]
      .filter((game) => game.source !== FOLDER_SCAN)
      .map((game) => pathKey(game.executable_path)),
  );
  const seenRows = seen?.filter((game) => !launcherKnows.has(pathKey(game.executable_path))) ?? null;
  const seenListed = new Set(seenRows?.map((game) => pathKey(game.executable_path)));
  const rows = results.filter((game) => game.source !== FOLDER_SCAN || !seenListed.has(pathKey(game.executable_path)));
  const chosen = rows.filter((game) => !game.already_added && selected.has(game.executable_path));

  async function handleScan() {
    try {
      setScanning(true);
      setShownFound(null);
      setError(null);
      setResults([]);
      setSelected(new Set());
      setApart(new Set());

      const [steamResult, launcherResult, folderResult] = await Promise.allSettled([
        api.discoverSteamGames(),
        api.discoverLauncherGames(),
        api.getDefaultScanPaths().then((paths) => (paths.length > 0 ? api.discoverGames(paths) : [])),
      ]);

      const failures: string[] = [];
      if (steamResult.status === "rejected") failures.push(`The Steam scan failed: ${describeError(steamResult.reason)}`);
      if (launcherResult.status === "rejected") failures.push(`Reading other launchers failed: ${describeError(launcherResult.reason)}`);
      if (folderResult.status === "rejected") failures.push(`The folder scan failed: ${describeError(folderResult.reason)}`);
      setError(failures.length > 0 ? failures.join(" ") : null);

      const steamGames = steamResult.status === "fulfilled" ? steamResult.value : [];
      const launcherGames = launcherResult.status === "fulfilled" ? launcherResult.value : [];
      const folderGames = folderResult.status === "fulfilled" ? folderResult.value : [];

      // Launcher entries win over folder matches for the same executable, and a
      // folder match inside a launcher game's install folder is the same game.
      const launcherFolders = [...steamGames, ...launcherGames]
        .map((game) => game.install_folder)
        .filter((folder): folder is string => Boolean(folder))
        .map(pathKey);
      const byPath = new Map<string, DiscoveredGame>();
      for (const game of [...steamGames, ...launcherGames, ...folderGames]) {
        const insideLauncherFolder =
          game.source === FOLDER_SCAN &&
          launcherFolders.some((folder) => pathKey(game.executable_path).startsWith(`${folder}/`));
        // Keyed as paths compare, since Steam may write its folder in other letters.
        const key = pathKey(game.executable_path);
        if (!insideLauncherFolder && !byPath.has(key)) byPath.set(key, game);
      }
      // A launcher's row of a program seen running wins, as it knows the launcher. A folder
      // find of one gives way to its row above, also of one added or dismissed while the
      // scan ran, which the list read when it began still holds.
      const launcherPaths = new Set([...steamGames, ...launcherGames].map((game) => pathKey(game.executable_path)));
      const keptSeen = (seen ?? []).filter((game) => !launcherPaths.has(pathKey(game.executable_path)));
      // Rows handled while the scan ran stay gone.
      setSeen((current) => current && current.filter((game) => !launcherPaths.has(pathKey(game.executable_path))));
      const seenPaths = new Set(keptSeen.map((game) => pathKey(game.executable_path)));
      for (const [path, game] of byPath) {
        if (game.source === FOLDER_SCAN && seenPaths.has(pathKey(path))) byPath.delete(path);
      }
      const merged = [...byPath.values()].sort((a, b) =>
        a.already_added !== b.already_added ? (a.already_added ? 1 : -1) : compareTitles(a.title, b.title),
      );
      setResults(merged);
      // What the player saw here the look for new games offers no more and adds once it runs.
      api.rememberOfferedGames(offeredPaths(merged)).catch((rememberError) => {
        console.warn("offered games not remembered", rememberError);
      });

      // Folder scan hits are guesses, so only launcher results start selected.
      setSelected(
        new Set(
          merged
            .filter((game) => !game.already_added && game.source !== FOLDER_SCAN)
            .map((game) => game.executable_path),
        ),
      );
      setScanned(true);
    } catch (scanError) {
      setError(describeError(scanError));
    } finally {
      setScanning(false);
    }
  }

  async function ignore(game: DiscoveredGame) {
    try {
      setError(null);
      await api.ignoreProgram(game.executable_path, game.title);
      setResults((previous) => previous.filter((entry) => entry.executable_path !== game.executable_path));
      setSelected((previous) => {
        const next = new Set(previous);
        next.delete(game.executable_path);
        return next;
      });
      // Its row under Seen running, which gave way to this one, goes too.
      const key = pathKey(game.executable_path);
      if (seen?.some((entry) => pathKey(entry.executable_path) === key)) {
        setSeen((previous) => previous && previous.filter((entry) => pathKey(entry.executable_path) !== key));
        seenGamesChanged();
      }
    } catch (ignoreError) {
      setError(describeError(ignoreError));
    }
  }

  async function addSeen(game: SeenGame) {
    try {
      setError(null);
      await api.importDiscoveredGames([game]);
      setSeen((previous) => previous && previous.filter((entry) => entry.executable_path !== game.executable_path));
      seenGamesChanged();
      onImported();
    } catch (addError) {
      setError(describeError(addError));
    }
  }

  async function ignoreSeen(game: SeenGame) {
    try {
      setError(null);
      await api.ignoreProgram(game.executable_path, game.title);
      setSeen((previous) => previous && previous.filter((entry) => entry.executable_path !== game.executable_path));
      seenGamesChanged();
    } catch (ignoreError) {
      setError(describeError(ignoreError));
    }
  }

  function toggleApart(path: string) {
    setApart((previous) => {
      const next = new Set(previous);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  function toggle(path: string) {
    setSelected((previous) => {
      const next = new Set(previous);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  async function handleImport() {
    if (chosen.length === 0) return;
    try {
      setImporting(true);
      setError(null);
      await api.importDiscoveredGames(
        chosen.map((game) => (apart.has(game.executable_path) ? { ...game, same_game: null } : game)),
      );
      onOpenChange(false);
      onImported();
    } catch (importError) {
      setError(describeError(importError));
    } finally {
      setImporting(false);
    }
  }

  const newCount = rows.filter((game) => !game.already_added).length;
  const selectedCount = chosen.length;
  const foundText = shownFound ? foundGamesText(shownFound) : null;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      {/* The body scrolls between a fixed header and footer, so Add stays in view in small windows. Before a scan, Enter starts it. */}
      <DialogContent
        grows
        initialFocus={(type) => (type !== "touch" && !scanned ? scanButton.current : true)}
        className="flex flex-col sm:max-w-2xl"
      >
        <DialogHeader>
          <DialogTitle>{foundText?.title ?? "Discover games"}</DialogTitle>
          <DialogDescription>
            {foundText?.description ??
              "Finds the games your launchers installed and looks through the usual game folders."}
          </DialogDescription>
        </DialogHeader>

        <div className="-mx-6 flex min-h-0 flex-col gap-5 overflow-y-auto px-6">
          {error && <Notice tone="warning">{error}</Notice>}

          {seenRows && seenRows.length > 0 && (
            <section aria-label="Seen running">
              <h3 className="label-small">Seen running</h3>
              <p className="mt-1 text-ui text-faint">
                Programs from your game folders that ran in front for at least{" "}
                {plural(SEEN_RUNNING_MIN_MS / MINUTE_MS, "minute")}. Vaultime notes no other program.
              </p>
              <ul className="mt-2 border-y border-rule">
                {seenRows.map((game) => (
                  <li key={game.executable_path} className="flex items-center gap-3 border-b border-rule py-2.5 last:border-b-0">
                    <span className="min-w-0 flex-1">
                      <span className="flex items-baseline gap-2">
                        <span className="truncate text-sm text-text">{game.title}</span>
                        <span className="label-small shrink-0 tabular-nums">
                          Ran {formatHoursMinutes(game.front_seconds * SECOND_MS)}
                        </span>
                      </span>
                      <PathText path={game.executable_path} className="block text-fine text-faint" />
                      {game.same_game && (
                        <span className="block truncate text-ui text-soft">
                          Adds it as another copy of {game.same_game.title} {whereFrom(game.same_game.launcher_source)}
                        </span>
                      )}
                    </span>
                    <Button variant="outline" size="sm" onClick={() => void addSeen(game)}>
                      Add
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      title="Never suggest it again and never track it."
                      onClick={() => void ignoreSeen(game)}
                    >
                      Not a game
                    </Button>
                  </li>
                ))}
              </ul>
            </section>
          )}

          {/* A scan takes a while, and it found nothing only once it is done. */}
          {scanning ? (
            <p role="status" className="flex items-center gap-2 text-sm text-faint">
              <Loader2 className="size-4 shrink-0 animate-spin" />
              Reading your launchers and looking through the usual game folders
            </p>
          ) : !scanned ? null : rows.length === 0 ? (
            <p className="text-sm text-faint">No games found. You can still add any game by hand.</p>
          ) : (
            <div>
              <div className="flex items-center justify-between pb-2">
                <p className="text-sm text-faint">
                  {showingFound ? plural(rows.length, "new game") : `${plural(rows.length, "game")} found`}
                  {newCount < rows.length && `, ${rows.length - newCount} already in your library`}
                </p>
                {/* Out by the padding of its buttons, so their words end where the list does. */}
                <div className="-mr-3 flex gap-1">
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={newCount === 0}
                    onClick={() =>
                      setSelected(
                        new Set(rows.filter((game) => !game.already_added).map((game) => game.executable_path)),
                      )
                    }
                  >
                    Select all
                  </Button>
                  <Button variant="ghost" size="sm" onClick={() => setSelected(new Set())}>
                    Select none
                  </Button>
                </div>
              </div>

              <ul className="border-y border-rule">
                {rows.map((game) => {
                  const isSelected = selected.has(game.executable_path);
                  const added = game.already_added;
                  const same = !added ? game.same_game : null;
                  return (
                    <li
                      key={game.executable_path}
                      className="group flex flex-wrap items-center border-b border-rule transition-colors last:border-b-0 hover:bg-raised/60"
                    >
                      <button
                        type="button"
                        aria-pressed={added || isSelected}
                        disabled={added}
                        onClick={() => toggle(game.executable_path)}
                        className="min-w-0 flex-1 py-2.5 text-left focus-visible:bg-raised focus-visible:outline-none disabled:opacity-50"
                      >
                        {/* The box keeps to the title, as a long path takes more lines at a larger text size. */}
                        <span className="flex items-center gap-3">
                          <span
                            aria-hidden="true"
                            className={cn(
                              "flex size-5 shrink-0 items-center justify-center rounded-md border",
                              added || isSelected ? "border-accent bg-accent text-accent-ink" : "border-hairline",
                            )}
                          >
                            {(added || isSelected) && <Check className="size-3.5" strokeWidth={2.5} />}
                          </span>
                          <span className="flex min-w-0 flex-1 items-baseline gap-2">
                            <span className="truncate text-sm text-text">{game.title}</span>
                            <span className="label-small shrink-0">
                              {added ? "In library" : sourceName(game.source)}
                            </span>
                          </span>
                        </span>
                        <PathText path={game.executable_path} className="block pl-8 text-fine text-faint" />
                      </button>
                      {!added && (
                        <button
                          type="button"
                          onClick={() => void ignore(game)}
                          title="Never suggest it again and never track it."
                          className="shrink-0 rounded-full px-2.5 py-1 text-xs text-faint opacity-0 transition-opacity group-hover:opacity-100 hover:text-text focus-visible:opacity-100 pointer-coarse:opacity-100 focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
                        >
                          Not a game
                        </button>
                      )}
                      {same && (
                        <label className="-mt-1.5 flex basis-full cursor-pointer items-center gap-2 pb-2.5 pl-8 text-ui text-soft pointer-coarse:min-h-12">
                          <input
                            type="checkbox"
                            checked={!apart.has(game.executable_path)}
                            onChange={() => toggleApart(game.executable_path)}
                            className="accent-accent"
                          />
                          <span className="min-w-0 truncate">
                            Same game as {same.title} {whereFrom(same.launcher_source)}
                          </span>
                        </label>
                      )}
                    </li>
                  );
                })}
              </ul>
              {showingFound && (
                <p className="pt-3 text-xs text-faint">
                  Games you leave out are not offered again. Discover in the library still lists everything.
                </p>
              )}
            </div>
          )}

          {/* Where a game played for a few minutes is, which a scan may not find either. */}
          {seen?.length === 0 && !showingFound && CAN.watchPrograms && (
            <p className="text-ui text-faint">
              A game you start from one of the usual game folders shows here under Seen running once it ran in front
              for {plural(SEEN_RUNNING_MIN_MS / MINUTE_MS, "minute")}, in one run or several.
            </p>
          )}
        </div>

        <DialogFooter>
          <DialogClose render={<Button variant="ghost" />}>{showingFound ? "Not now" : "Cancel"}</DialogClose>
          {/* The scan is the dialog's own step until it found something to add. */}
          <Button ref={scanButton} variant={scanned ? "outline" : "default"} onClick={handleScan} disabled={scanning}>
            {scanning ? <Loader2 className="size-4 animate-spin" /> : <Search className="size-4" />}
            {scanning ? "Scanning" : !scanned ? "Start the scan" : showingFound ? "Show everything" : "Scan again"}
          </Button>
          {scanned && newCount > 0 && (
            <Button onClick={handleImport} disabled={importing || selectedCount === 0}>
              {importing && <Loader2 className="size-4 animate-spin" />}
              {importing ? "Adding" : `Add ${plural(selectedCount, "game")}`}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
