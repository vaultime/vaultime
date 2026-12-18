// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useMemo, useState, type ComponentType, type KeyboardEvent } from "react";
import { matchPath, useLocation, useNavigate } from "react-router";
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import {
  ArrowLeft,
  Eye,
  EyeOff,
  FileJson,
  FileSpreadsheet,
  HardDriveDownload,
  Heart,
  HeartOff,
  Hourglass,
  Keyboard,
  Newspaper,
  Plus,
  RefreshCw,
  Search,
  Settings2,
  Share,
  X,
} from "lucide-react";
import { ErrorLine } from "@/components/layout/ErrorLine";
import { LauncherMark } from "@/components/brand/LauncherMark";
import { Dialog } from "@/components/ui/dialog";
import { Cover } from "@/components/media/Cover";
import { GameStatusIcon } from "@/components/status/GameStatusIcon";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { useLibrary } from "@/features/library/library-context";
import { useUpdates } from "@/features/updates/update-context";
import { anchorOf } from "@/lib/anchors";
import {
  PALETTE_GAMES_IDLE,
  PALETTE_GAMES_SEARCHING,
  PALETTE_NOTE_SNIPPET_GRAPHEMES,
  PALETTE_NOTE_SNIPPET_LEAD_GRAPHEMES,
  PALETTE_NOTES_MIN_CHARS,
  PALETTE_NOTES_SEARCHING,
} from "@/lib/constants";
import { otherDialogOpen } from "@/lib/found-games";
import { GAME_STATUS_LABELS, GAME_STATUSES } from "@/lib/game-status";
import { launcherCounts, launcherTitle } from "@/lib/launchers";
import { CAN, ANY_DEVICE, DEVICE, PHONE, shortcutLabel, type Capabilities } from "@/lib/platform";
import { findWords, foldText, matchesGame, matchesSearch, searchWords, snippetOf, type SnippetPart } from "@/lib/search";
import { lineOfCopies } from "@/lib/sessions";
import { stepsAside } from "@/lib/game-metadata";
import * as api from "@/lib/tauri";
import { compareTimes, formatDate, formatHoursShort, parseVaultimeDate } from "@/lib/time";
import { cn, describeError, logFailure } from "@/lib/utils";
import { plural } from "@/lib/words";
import { PLACES } from "./places";
import { PLACE_KEYS, SHORTCUTS_KEY } from "./shortcuts";

interface Command {
  id: string;
  label: string;
  hint: string;
  kind: "Game" | "Note" | "Launcher" | "Page" | "Action" | "Setting";
  /** A note's words around what matched, shown in place of its label, which holds the whole note. */
  snippet?: SnippetPart[];
  /** Shown only while cloud backup is on. */
  cloud?: boolean;
  /** Shown only once this year has play. */
  played?: boolean;
  /** What the build must be able to do for the command to show. */
  needs?: keyof Capabilities;
  /** Where the command goes. */
  to?: string;
  /** What the command does, in place of going somewhere. */
  run?: () => Promise<unknown>;
  cover?: { title: string; src: string | null };
  /** The launcher whose mark stands in for a cover. */
  launcher?: string;
  /** The icon in its tile, where it has no cover or launcher. */
  icon?: ComponentType<{ className?: string }>;
  /** The key that runs it with Ctrl, or Command on a Mac. */
  shortcut?: string;
}

const FIXED: Command[] = [
  ...PLACES.map(({ id, label, hint, to, cloud, played, icon }) => ({
    id,
    label,
    hint,
    kind: "Page" as const,
    to,
    cloud,
    played,
    icon,
    shortcut: CAN.openPlacesByKey ? PLACE_KEYS[id] : undefined,
  })),
  { id: "action-add", icon: Plus, label: "Add a game", hint: "Pick its program by hand", kind: "Action", to: "/library?add=1", needs: "useFiles" },
  {
    id: "action-discover",
    icon: Search,
    label: "Discover games",
    hint: PHONE ? `Pick the games on this ${DEVICE}` : "Scan Steam and the folders of other launchers",
    kind: "Action",
    to: "/library?discover=1",
  },
  {
    id: "action-share-year",
    icon: Share,
    label: "Share your year",
    hint: "A picture of your year in play to post",
    kind: "Action",
    to: "/stats?share=1",
    needs: "shareImages",
    played: true,
  },
  {
    id: "action-backup",
    icon: HardDriveDownload,
    label: "Save a backup",
    hint: CAN.useFiles ? "Pick a folder and save everything now" : "Save everything now as one file",
    kind: "Action",
    to: "/settings?do=backup#local-backups",
    needs: "saveFiles",
  },
  { id: "action-export-csv", icon: FileSpreadsheet, label: "Export as CSV", hint: "Every session for a spreadsheet", kind: "Action", to: "/settings?do=export-csv#export", needs: "saveFiles" },
  { id: "action-whats-new", icon: Newspaper, label: "What's new", hint: "The changes in this version of Vaultime", kind: "Action", to: "/settings?do=whats-new#about", needs: "goOnline" },
  { id: "action-export-json", icon: FileJson, label: "Export as JSON", hint: "Sessions, games, statuses and earlier playtime", kind: "Action", to: "/settings?do=export-json#export", needs: "saveFiles" },
  { id: "setting-idle", label: "Idle time", hint: "When time stops counting as active", kind: "Setting", to: "/settings#tracking", needs: "trackLive" },
  { id: "setting-this-pc", label: `This ${DEVICE}`, hint: "Its name and the ledger of its sessions", kind: "Setting", to: `/settings#${anchorOf(`This ${DEVICE}`)}`, needs: "meetOtherPcs" },
  { id: "setting-other-pcs", label: `Other ${ANY_DEVICE}s`, hint: `Merge the sessions of another ${ANY_DEVICE} from its backup`, kind: "Setting", to: `/settings#${anchorOf(`Other ${ANY_DEVICE}s`)}`, needs: "meetOtherPcs" },
  {
    id: "setting-devices-at-home",
    label: "Devices at home",
    // A phone pairs with a computer, which shows the code.
    hint: PHONE ? "Sync with your computer over your network at home" : `Pair a phone or another ${ANY_DEVICE} over your network at home`,
    kind: "Setting",
    to: "/settings#devices-at-home",
    needs: "pairDevices",
  },
  {
    id: "setting-backups",
    label: "Local backups",
    hint: CAN.useFiles ? "Save, restore and where daily backups go" : "Save and restore a backup file",
    kind: "Setting",
    to: "/settings#local-backups",
    needs: "saveFiles",
  },
  { id: "setting-cloud", label: "Cloud backup", hint: "Turn the Cloud page on or off", kind: "Setting", to: "/settings#cloud-backup", needs: "cloudBackup" },
  {
    id: "setting-appearance",
    label: "Appearance",
    hint: PHONE ? "Light or dark, ground, accent and background" : "Light or dark, text size, ground, accent and background",
    kind: "Setting",
    to: "/settings#appearance",
  },
  { id: "setting-window", label: "Window size", hint: "Compact to Extra large, or free", kind: "Setting", to: "/settings#window", needs: "sizeWindow" },
  { id: "setting-journal", label: "Steam screenshots", hint: "Show them under their sessions in the journal", kind: "Setting", to: "/settings#journal", needs: "readSteam" },
  { id: "setting-ignored", label: "Ignored programs", hint: "Programs that are no game", kind: "Setting", to: "/settings#ignored-programs", needs: "watchPrograms" },
  { id: "setting-earlier", label: "Earlier playtime", hint: "Steam's count from before Vaultime", kind: "Setting", to: "/settings#earlier-playtime", needs: "watchPrograms" },
  { id: "setting-about", label: "About", hint: "Version, license and updates", kind: "Setting", to: "/settings#about", needs: "goOnline" },
];

/** "Fri, 23 Oct", the day a session began, with the year where it is not that of `today`. */
function noteDay(startedAt: string, today: string): string {
  const day = parseVaultimeDate(startedAt);
  const thisYear = day.getFullYear() === parseVaultimeDate(today).getFullYear();
  return formatDate(day, { weekday: "short", day: "numeric", month: "short", year: thisYear ? undefined : "numeric" });
}

/** The palette over the page, or filling a phone's window as its search page. */
export function CommandPalette({
  open,
  onOpenChange,
  fullScreen = false,
  listLaunchers = false,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  fullScreen?: boolean;
  /** Whether it lists the launchers before a search, as no rail of the window does. */
  listLaunchers?: boolean;
}) {
  const navigate = useNavigate();
  const location = useLocation();
  const { visible: summaries, summaries: everyGame, sessions, folded, notes, today, setStatus, setFavorite, refresh } =
    useLibrary();
  // Which games show, as the totals of each move with every read while a
  // game runs.
  const shownKey = JSON.stringify(summaries.map((summary) => summary.game.id).sort());
  // The notes of shown games, folded once as the palette opens, so a key
  // only looks through them, by the line that shows each, the newest first.
  // A note on a copy that no line shows, or whose line is of another game,
  // is left out, as nothing opens it, and a line lists the same words once,
  // as it shows them once.
  const searchedNotes = useMemo(() => {
    if (!open) return [];
    const shown = new Set(JSON.parse(shownKey) as string[]);
    const byId = new Map(sessions.map((session) => [session.id, session]));
    const lineOf = lineOfCopies(folded.lines);
    const listed = new Set<string>();
    return sessions
      .flatMap((session) => {
        const note = notes[session.id];
        const line = byId.get(lineOf.get(session.id) ?? session.id);
        if (!note || folded.unshown.has(session.id) || !shown.has(session.game_id) || line?.game_id !== session.game_id) return [];
        return [{ session, line, note }];
      })
      .sort((a, b) => compareTimes(b.line.started_at_wall, a.line.started_at_wall))
      .flatMap(({ session, line, note }) => {
        const words = `${line.id} ${note}`;
        if (listed.has(words)) return [];
        listed.add(words);
        return [{ session, line, text: foldText(note) }];
      });
  }, [open, sessions, folded, notes, shownKey]);
  const updates = useUpdates();
  const { enabled: cloudEnabled } = useCloudSession();
  // On a game's page, things to do with that game come first.
  const pageGameId = matchPath("/library/:gameId", location.pathname)?.params.gameId;
  const pageGame = everyGame.find((summary) => summary.game.id === pageGameId);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState(0);
  // Why the last action failed. The palette stays open to say so.
  const [failure, setFailure] = useState<string | null>(null);
  const [running, setRunning] = useState(false);

  const results = useMemo(() => {
    const matches = (text: string) => matchesSearch(text, query);
    const games: Command[] = summaries
      .filter(({ game, otherTitles }) => matchesGame(game.title, otherTitles, query))
      .slice(0, query.trim() ? PALETTE_GAMES_SEARCHING : PALETTE_GAMES_IDLE)
      .map(({ game, cover, totalMs }) => ({
        id: `game-${game.id}`,
        label: game.title,
        hint: totalMs > 0 ? `${formatHoursShort(totalMs)} played` : "Not played yet",
        kind: "Game",
        to: `/library/${game.id}`,
        cover: { title: game.title, src: cover },
      }));
    // From a word of a few letters on, as one letter is in nearly every note.
    // The words are folded once for every note.
    const noteHits: Command[] = [];
    const words = searchWords(query);
    if (words.some((word) => [...word].length >= PALETTE_NOTES_MIN_CHARS)) {
      const shown = new Map(summaries.map((summary) => [summary.game.id, summary]));
      for (const { session, line, text } of searchedNotes) {
        const summary = shown.get(session.game_id);
        const found = findWords(text, words);
        if (!summary || !found) continue;
        noteHits.push({
          id: `note-${session.id}`,
          label: text.text,
          snippet: snippetOf(text.text, found, PALETTE_NOTE_SNIPPET_GRAPHEMES, PALETTE_NOTE_SNIPPET_LEAD_GRAPHEMES),
          hint: `${summary.game.title}, ${noteDay(line.started_at_wall, today)}`,
          kind: "Note",
          to: `/journal?session=${encodeURIComponent(session.id)}`,
          cover: { title: summary.game.title, src: summary.cover },
        });
        if (noteHits.length === PALETTE_NOTES_SEARCHING) break;
      }
    }
    // The wide rail lists them already, so there they come up only for a search.
    const launchers: Command[] = query.trim() || listLaunchers
      ? launcherCounts(summaries)
          .map(({ launcher, count }) => ({
            id: `launcher-${launcher}`,
            label: launcherTitle(launcher),
            hint: plural(count, "game"),
            kind: "Launcher" as const,
            to: `/library?launcher=${encodeURIComponent(launcher)}`,
            launcher,
          }))
          .filter((command) => matches(command.label))
      : [];
    // Hidden games count in the year as well. A game's newest play ending this year puts play in it.
    const year = parseVaultimeDate(today).getFullYear();
    const played = everyGame.some(
      ({ lastPlayedAt }) => lastPlayedAt !== null && parseVaultimeDate(lastPlayedAt).getFullYear() === year,
    );
    const fixed: Command[] = [
      ...FIXED.filter(
        (command) =>
          (cloudEnabled || !command.cloud) && (played || !command.played) && (!command.needs || CAN[command.needs]),
      ),
    ];
    // A phone shows the shortcuts only once a keyboard and a mouse came along.
    if (!PHONE || window.matchMedia("(any-pointer: fine)").matches) {
      const search = new URLSearchParams(location.search);
      search.set("shortcuts", "1");
      fixed.push({
        id: "action-shortcuts",
        label: "Keyboard shortcuts",
        hint: "Every shortcut and what it does",
        kind: "Action",
        icon: Keyboard,
        to: `${location.pathname}?${search}`,
        shortcut: SHORTCUTS_KEY,
      });
    }
    // A package manager that installed Vaultime brings its updates.
    if (!updates.managedBy && CAN.updateItself) {
      fixed.push({
        id: "action-updates",
        label: "Check for updates",
        hint: "Look for a new version of Vaultime now",
        kind: "Action",
        icon: RefreshCw,
        to: "/settings#about",
        run: updates.check,
      });
    }
    const forGame: Command[] = [];
    if (pageGame) {
      const { game, status, favorite } = pageGame;
      forGame.push({
        id: "favorite",
        label: favorite ? `Remove ${game.title} from favorites` : `Add ${game.title} to favorites`,
        hint: "Favorites have their own row in the library",
        kind: "Action",
        icon: favorite ? HeartOff : Heart,
        run: () => setFavorite(game.id, !favorite),
      });
      for (const next of GAME_STATUSES.filter((entry) => entry !== status)) {
        forGame.push({
          id: `status-${next}`,
          label: `Mark ${game.title} as ${GAME_STATUS_LABELS[next].toLowerCase()}`,
          hint: "Its status in the library and the journal",
          kind: "Action",
          icon: ({ className }) => <GameStatusIcon status={next} className={className} />,
          run: () => setStatus(game.id, next),
        });
      }
      if (status) {
        forGame.push({
          id: "status-none",
          label: `Clear the status of ${game.title}`,
          hint: "No status in the library",
          kind: "Action",
          icon: X,
          run: () => setStatus(game.id, "none"),
        });
      }
      forGame.push({
        id: "hide",
        label: game.is_hidden ? `Show ${game.title} in the library` : `Hide ${game.title}`,
        hint: "Still tracked either way",
        kind: "Action",
        icon: game.is_hidden ? Eye : EyeOff,
        run: () => api.updateGame(game.id, { is_hidden: !game.is_hidden }).then(refresh),
      });
      const stepping = stepsAside(game);
      forGame.push({
        id: "steps-aside",
        label: stepping ? `Count ${game.title} always` : `Count ${game.title} only when no other game runs`,
        hint: stepping ? "Its time beside other games counts again" : "For launchers and game clients",
        kind: "Action",
        icon: Hourglass,
        run: () => api.setGameStepsAside(game.id, !stepping).then(refresh),
      });
    }
    return [
      ...forGame.filter((command) => matches(command.label)),
      ...games,
      ...noteHits,
      ...launchers,
      ...fixed.filter((command) => matches(command.label) || matches(command.hint)),
    ];
  }, [query, searchedNotes, listLaunchers, summaries, everyGame, today, pageGame, setStatus, setFavorite, refresh, updates.check, updates.managedBy, cloudEnabled, location]);

  const active = Math.min(selected, Math.max(results.length - 1, 0));
  // The option the arrow keys move to scrolls into the list's view.
  const activeId = open ? results[active]?.id : undefined;
  useEffect(() => {
    if (activeId) document.getElementById(`command-${activeId}`)?.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  // Start over every time it closes, also by Ctrl+K, which the shell handles.
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (!open) {
      setQuery("");
      setSelected(0);
      setFailure(null);
    }
  }

  async function run(command: Command | undefined) {
    if (!command || running) return;
    if (command.to) {
      onOpenChange(false);
      // The page it goes to shows how it went, like Settings, About for the update check.
      if (command.run) void command.run().catch(logFailure(command.label));
      // The page in front and a dialog of it take its place in the history,
      // so going on or closing it, also with Android's back, leaves no step behind.
      const target = new URL(command.to, window.location.origin);
      const here = target.pathname === location.pathname;
      const same = here && target.search === location.search && target.hash === location.hash;
      navigate(command.to, { replace: same || (here && otherDialogOpen(target.searchParams, false)) });
      return;
    }
    setRunning(true);
    setFailure(null);
    try {
      await command.run?.();
      onOpenChange(false);
    } catch (error) {
      setFailure(`That did not work. ${describeError(error)}`);
    } finally {
      setRunning(false);
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setSelected((active + 1) % Math.max(results.length, 1));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setSelected((active - 1 + results.length) % Math.max(results.length, 1));
    } else if (event.key === "Enter") {
      event.preventDefault();
      void run(results[active]);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Backdrop className="fixed inset-0 z-50 bg-ink/80 data-open:animate-in data-open:fade-in-0 data-closed:animate-out data-closed:fade-out-0" />
        <DialogPrimitive.Popup
          // Tells it from the dialogs a shortcut that leaves the page waits for, see `dialogOpen`.
          data-palette=""
          aria-label="Command palette"
          className={cn(
            "fixed z-50 flex flex-col overflow-hidden bg-surface outline-none data-open:animate-in data-open:fade-in-0 data-closed:animate-out data-closed:fade-out-0",
            fullScreen
              ? "inset-0 pt-[var(--inset-top,0px)] pb-[var(--inset-bottom,0px)]"
              : "top-[18vh] left-1/2 w-[min(640px,calc(100%-2rem))] -translate-x-1/2 rounded-2xl border border-hairline shadow-2xl shadow-scrim/50 data-open:zoom-in-95",
          )}
        >
          <div className="flex items-center border-b border-rule">
            {/* Outside the label, which would otherwise hand it every tap on the row. */}
            {fullScreen && (
              <DialogPrimitive.Close
                aria-label="Close the search"
                className="ml-1 flex size-12 shrink-0 items-center justify-center rounded-full text-soft hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
              >
                <ArrowLeft className="size-5" strokeWidth={1.8} />
              </DialogPrimitive.Close>
            )}
            <label className={cn("flex min-h-14 min-w-0 flex-1 items-center gap-3 text-faint", fullScreen ? "pr-4 pl-2" : "px-5")}>
              {!fullScreen && <Search className="size-[18px] shrink-0" strokeWidth={1.6} />}
              <input
                // eslint-disable-next-line jsx-a11y-x/no-autofocus -- the player just opened the palette to type in it
                autoFocus
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  setSelected(0);
                  setFailure(null);
                }}
                onKeyDown={onKeyDown}
                placeholder="Search games, notes, pages and actions"
                aria-label="Search games, notes, pages and actions"
                role="combobox"
                aria-expanded="true"
                aria-controls="command-results"
                aria-activedescendant={results[active] ? `command-${results[active].id}` : undefined}
                // As wide as the popup at most, also where the search fills a wide window.
                className="min-w-0 max-w-[640px] flex-1 bg-transparent text-base text-text outline-none placeholder:text-faint"
              />
              {!fullScreen && (
                <kbd className="rounded-[5px] border border-hairline px-1.5 py-0.5 font-mono text-fine pointer-coarse:hidden">Esc</kbd>
              )}
            </label>
          </div>
          {failure && (
            <ErrorLine className="border-b border-rule px-5 py-3 text-sm">{failure}</ErrorLine>
          )}

          <ul
            id="command-results"
            role="listbox"
            aria-label="Results"
            className={cn("overflow-y-auto p-1.5", fullScreen ? "min-h-0 flex-1" : "max-h-[360px]")}
          >
            {results.length === 0 && <li className="px-4 py-6 text-center text-sm text-faint">Nothing matches "{query}".</li>}
            {results.map((command, index) => (
              // eslint-disable-next-line jsx-a11y-x/click-events-have-key-events -- the search field takes the keys and points at the option
              <li
                key={command.id}
                id={`command-${command.id}`}
                role="option"
                // A note is read whole, not as its cut snippet.
                aria-label={command.snippet ? `${command.label}, ${command.hint}, ${command.kind}` : undefined}
                aria-selected={index === active}
                // A move and not an enter, as the list opens and scrolls under a pointer at rest.
                onMouseMove={() => setSelected(index)}
                onClick={() => void run(command)}
                className={cn(
                  "flex min-h-[52px] cursor-pointer items-center gap-3 rounded-[10px] px-3.5 py-2",
                  index === active && "bg-raised",
                )}
              >
                {command.cover && (
                  <Cover title={command.cover.title} src={command.cover.src} variant="tile" className="size-8 text-base" />
                )}
                {command.launcher && (
                  <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-glint/6 text-soft">
                    <LauncherMark launcher={command.launcher} className="size-4" />
                  </span>
                )}
                {!command.cover && !command.launcher && <CommandIcon command={command} />}
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  {/* A row wraps rather than cut what it says, as a larger text makes a long hint reach past it. */}
                  {command.snippet ? (
                    <span className="font-prose text-row leading-snug break-words text-soft">
                      {command.snippet.map((part, at) =>
                        part.mark ? (
                          <mark key={at} className="rounded-[3px] bg-accent/25 text-text">
                            {part.text}
                          </mark>
                        ) : (
                          <span key={at}>{part.text}</span>
                        ),
                      )}
                    </span>
                  ) : (
                    <span className="text-sm break-words text-text">{command.label}</span>
                  )}
                  <span className="text-xs break-words text-faint">{command.hint}</span>
                </span>
                {/* Only with a mouse, as a touch screen has no keys to show. */}
                {command.shortcut && (
                  <kbd className="shrink-0 rounded-[5px] px-1.5 py-0.5 font-mono text-fine text-faint ring-1 ring-glint/12 ring-inset pointer-coarse:hidden">
                    {shortcutLabel(command.shortcut)}
                  </kbd>
                )}
                <span
                  className="text-xs text-faint"
                  data-layout-allow="off-center -- the kind sits in the middle of its row, whose title and hint may wrap on a phone"
                >
                  {command.kind}
                </span>
              </li>
            ))}
          </ul>
        </DialogPrimitive.Popup>
      </DialogPrimitive.Portal>
    </Dialog>
  );
}

/** The tile of a page, an action or a setting, in the place a game has its cover. */
function CommandIcon({ command }: { command: Command }) {
  // Settings share the cog. Any other command names its own icon.
  const Icon = command.icon ?? (command.kind === "Setting" ? Settings2 : null);
  return (
    <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-glint/6 text-soft">
      {Icon && <Icon className="size-4" />}
    </span>
  );
}
