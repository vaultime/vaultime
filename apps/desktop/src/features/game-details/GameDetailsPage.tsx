// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useMemo, useRef, useState } from "react";
import { Link, Navigate, useNavigate, useParams } from "react-router";
import { Eye, EyeOff, Pencil, Plus, Square, Timer, Trash2 } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { PathText } from "@/components/layout/PathText";
import {
  TintedHeader,
  TintedOverline,
  TintedSentence,
  TintedTitle,
} from "@/components/layout/Tinted";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { Button } from "@/components/ui/button";
import { DeleteGameDialog } from "@/features/library/components/DeleteGameDialog";
import { EditGameDialog } from "@/features/library/components/EditGameDialog";
import { useLibrary, usePlaying } from "@/features/library/library-context";
import { useAwayTimer } from "@/features/away/away-timer-context";
import { AddSessionDialog } from "@/features/game-details/AddSessionDialog";
import { GameHistory } from "@/features/game-details/GameHistory";
import { FavoriteButton, StatusPicker } from "@/features/game-details/StatusPicker";
import { SessionLine } from "@/features/sessions/components/SessionLine";
import { MarkRows } from "@/components/marks/MarkRows";
import { useAppearance } from "@/features/appearance/appearance-context";
import { markColors } from "@/lib/game-tint";
import { marksBySession, shelfMarks } from "@/lib/marks";
import { ANDROID_LAUNCHER, GAME_RECENT_SESSIONS, MINUTE_MS } from "@/lib/constants";
import { COUNTED_ON_ANDROID } from "@/lib/launchers";
import { countedBySteam, launchersOf, whereFrom } from "@/lib/links";
import { runtimeByHour } from "@/lib/play-totals";
import { gamePlaytime, noSessionsYet } from "@/lib/sentences";
import { STAND_IN_HINT, isStandIn, stepsAside } from "@/lib/game-metadata";
import * as api from "@/lib/tauri";
import { foldedNotes, lineOfCopies, sessionLines, showAllLines } from "@/lib/sessions";
import { formatCalendarDay, formatHoursMinutes, parseVaultimeDate, startOfDay, toDayKey } from "@/lib/time";
import type { FolderMatch, Game, GameAssetView, SessionEvent } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import { capitalize } from "@/lib/words";
import { AsideSection, EarlierSection, TotalRow } from "./Aside";
import { MarkShelf } from "./MarkShelf";
import { CoverPicker } from "./CoverPicker";
import { EventLog } from "./EventLog";
import { ForeignGameRows, LinkedGameRows, SameGameRow, StepsAsideRow } from "./TrackingRows";
import { DEVICE } from "@/lib/platform";

/** How the tracker recognizes the game, by what it makes of its install folder. */
const MATCHED_BY: Record<FolderMatch, string> = {
  unused: "Matched by its full path.",
  counts:
    "Matched by its full path, or by any game program in its install folder, since its launcher starts games in steps.",
  refused: "Matched by its full path, as its install folder is a whole drive or share.",
};

export function GameDetailsPage() {
  const { gameId } = useParams();
  // A fresh page per game, so nothing from the last game lingers while loading.
  return gameId ? <GamePage key={gameId} gameId={gameId} /> : null;
}

function GamePage({ gameId }: { gameId: string }) {
  const navigate = useNavigate();
  const {
    summaries,
    sessions: allSessions,
    folded,
    before,
    milestones,
    loaded,
    refresh,
    notes,
    saveNote,
    setStatus,
    setFavorite,
    links,
    thisDeviceId,
  } = useLibrary();
  const awayTimer = useAwayTimer();
  const [events, setEvents] = useState<SessionEvent[]>([]);
  const [assets, setAssets] = useState<GameAssetView[]>([]);
  const [showAll, setShowAll] = useState(false);
  const [addingSession, setAddingSession] = useState(false);
  const [editing, setEditing] = useState<Game | null>(null);
  const [deleting, setDeleting] = useState<Game | null>(null);
  // What went wrong with the last change made on the page, like hiding the game.
  const [actionError, setActionError] = useState<string | null>(null);
  const [steppingError, setSteppingError] = useState<string | null>(null);
  const hideButton = useRef<HTMLButtonElement>(null);

  const summary = summaries.find((entry) => entry.game.id === gameId);
  const { lines: sessions, copiesOf, ownCopyOf } = useMemo(
    () => sessionLines(allSessions, folded, (session) => session.game_id === gameId),
    [allSessions, folded, gameId],
  );
  const playing = usePlaying().has(gameId);
  const { accentHues, mode } = useAppearance();
  const gameMarks = milestones[gameId];
  const sessionMarks = useMemo(() => {
    const lineOfCopy = lineOfCopies(folded.lines);
    return marksBySession(gameMarks, (sessionId) => lineOfCopy.get(sessionId) ?? sessionId);
  }, [gameMarks, folded]);

  // Events explain flagged sessions. Reload them whenever the sessions change, and on Try again.
  const [eventsError, setEventsError] = useState<string | null>(null);
  const [eventsAttempt, setEventsAttempt] = useState(0);
  useEffect(() => {
    let cancelled = false;
    api
      .getNotableEventsForGame(gameId)
      .then((next) => {
        if (cancelled) return;
        setEvents(next);
        setEventsError(null);
      })
      .catch((readError) => {
        if (!cancelled) setEventsError(describeError(readError));
      });
    return () => {
      cancelled = true;
    };
  }, [gameId, sessions, eventsAttempt]);

  // When the game is played, from the core, for the sentence under its title.
  const firstPlayedAt = summary?.firstPlayedAt ?? null;
  const [hours, setHours] = useState<number[] | null>(null);
  useEffect(() => {
    let cancelled = false;
    const tomorrow = toDayKey(startOfDay(new Date(), 1));
    const from = firstPlayedAt ? toDayKey(parseVaultimeDate(firstPlayedAt)) : tomorrow;
    (firstPlayedAt ? api.getPlayTotals(from, tomorrow, "hour_of_week", gameId) : Promise.resolve([]))
      .then((totals) => {
        if (!cancelled) setHours(runtimeByHour(totals));
      })
      .catch((error: unknown) => {
        logFailure("loading when the game is played")(error);
        if (!cancelled) setHours([]);
      });
    return () => {
      cancelled = true;
    };
  }, [gameId, firstPlayedAt, sessions]);

  // Whether the programs in the install folder count too, as the tracker decides it.
  const folder = summary?.game.install_folder;
  const launcher = summary?.game.launcher_source;
  const program = summary?.game.executable_path;
  const [folderMatch, setFolderMatch] = useState<FolderMatch | null>(null);
  useEffect(() => {
    let cancelled = false;
    api
      .getFolderMatch(gameId)
      .then((next) => {
        if (!cancelled) setFolderMatch(next);
      })
      .catch(logFailure("asking whether the game's install folder counts"));
    return () => {
      cancelled = true;
    };
  }, [gameId, folder, launcher, program]);

  useEffect(() => {
    let cancelled = false;
    api
      .listGameAssets(gameId)
      .then((next) => {
        if (!cancelled) setAssets(next);
      })
      .catch(logFailure("loading the game's artwork"));
    return () => {
      cancelled = true;
    };
  }, [gameId]);

  if (!loaded) return null;

  // A game that counts as another one has its page there.
  const countsAs = links.find((link) => link.game_id === gameId)?.linked_game_id;
  if (!summary && countsAs) return <Navigate to={`/library/${countsAs}`} replace />;

  if (!summary) {
    return (
      <div className="px-(--gutter) pt-12">
        <h1 className="font-display text-title">This game is not in your library</h1>
        <p className="mt-3 text-faint">It may have been deleted.</p>
        <Button variant="outline" className="mt-6" nativeButton={false} render={<Link to="/library" />}>
          Back to the library
        </Button>
      </div>
    );
  }

  const { game, art, tint, checking } = summary;
  // The game's color, as the journal draws it.
  const markColor = markColors([tint.colors], accentHues, mode)[0].color;
  const shelf = gameMarks && summary.totalMs >= MINUTE_MS ? gameMarks : undefined;
  // The totals keep a row only where the line of marks does not show it.
  const shelved = new Set(shelfMarks(shelf).map((mark) => mark.what.kind));
  const shown = showAll ? sessions : sessions.slice(0, GAME_RECENT_SESSIONS);

  function onAssetsChanged(next: GameAssetView[]) {
    setAssets(next);
    // Covers and tints live in the library state.
    refresh().catch(() => {});
  }

  async function setStepping(next: boolean) {
    try {
      setSteppingError(null);
      await api.setGameStepsAside(game.id, next);
      await refresh();
    } catch (error) {
      setSteppingError(describeError(error));
    }
  }

  async function setHidden(hidden: boolean): Promise<boolean> {
    try {
      setActionError(null);
      await api.updateGame(game.id, { is_hidden: hidden });
      await refresh();
      return true;
    } catch (error) {
      setActionError(describeError(error));
      return false;
    }
  }

  async function changeFavorite(favorite: boolean) {
    try {
      setActionError(null);
      await setFavorite(game.id, favorite);
    } catch (error) {
      setActionError(describeError(error));
    }
  }

  async function changeStatus(status: Parameters<typeof setStatus>[1]) {
    try {
      setActionError(null);
      await setStatus(game.id, status);
    } catch (error) {
      setActionError(describeError(error));
    }
  }

  // A game of another device, or one without a program, has no play this device counts.
  const countedHere = !game.origin_device_id && (game.launcher_source === ANDROID_LAUNCHER || Boolean(game.executable_path));
  // A stand-in waits to be linked to the game it is or removed, not played.
  const standIn = isStandIn(game);

  return (
    <div className="pb-16">
      <TintedHeader tint={tint} backdrop={art} className="pt-[calc(var(--top-bar)+1.75rem)] pb-9">
        <div className="flex items-end gap-10">
          <div className="min-w-0 flex-1">
            <TintedOverline tint={tint}>
              <Link to="/library" className="hover:underline">
                Library
              </Link>
              <span aria-hidden="true">/</span>
              {/* A stand-in names no launcher, as it was added by no one. */}
              <span>
                {standIn ? "Stand-in" : (launchersOf(game, links, thisDeviceId) ?? capitalize(whereFrom(game.launcher_source)))}
              </span>
              {playing && (
                <>
                  <span aria-hidden="true">/</span>
                  <span className="size-2 rounded-full bg-accent ring-3 ring-accent/25" />
                  <span>Playing now</span>
                </>
              )}
            </TintedOverline>
            <TintedTitle tint={tint} text={game.title} />
            {/* Room for two lines, so the header keeps its height from game to game. */}
            <TintedSentence tint={tint} className="min-h-[2.6em]">
              {hours && <PhraseText phrase={gamePlaytime(summary, hours, countedHere)} />}
            </TintedSentence>
            <div className="mt-6 flex items-center gap-2 pointer-coarse:gap-4">
              <StatusPicker
                tint={tint}
                status={summary.status}
                since={summary.statusSince}
                onChange={(status) => void changeStatus(status)}
              />
              <FavoriteButton
                tint={tint}
                favorite={summary.favorite}
                onChange={(favorite) => void changeFavorite(favorite)}
              />
            </div>
          </div>
          <Cover
            title={game.title}
            src={art}
            variant="card"
            className="hidden h-[200px] w-[150px] p-3.5 text-2xl shadow-2xl shadow-scrim/40 lg:flex xl:h-[288px] xl:w-[216px]"
          />
        </div>
      </TintedHeader>

      <div className="grid grid-cols-[minmax(0,1fr)] xl:grid-cols-[minmax(0,1fr)_340px]">
        <div className="flex min-w-0 flex-col gap-10 px-(--gutter) pt-8 xl:pr-10">
          {(game.is_hidden || standIn || actionError) && (
            <div className="-mb-4 flex flex-col gap-3">
              {standIn && <Notice>{STAND_IN_HINT}</Notice>}
              {game.is_hidden && (
                <Notice>
                  Hidden from the library. Vaultime still tracks it, and its sessions count in the journal and your
                  totals.
                  <Button
                    variant="outline"
                    size="sm"
                    // The notice goes with the button, so the focus goes to Hide.
                    onClick={() => void setHidden(false).then((shown) => shown && hideButton.current?.focus())}
                  >
                    <Eye className="size-3.5" />
                    Show in library
                  </Button>
                </Notice>
              )}
              {actionError && <Notice tone="warning">{actionError}</Notice>}
            </div>
          )}

          <GameHistory gameId={game.id} sessions={sessions} tint={tint} title={game.title} />

          {shelf && <MarkShelf marks={shelf} color={markColor} />}

          <section aria-labelledby="sessions-title">
            <div className="mb-1.5 flex flex-wrap items-baseline justify-between gap-x-4">
              <h2 id="sessions-title" className="font-display text-lg">
                {showAll ? "Every session" : "Recent sessions"}
              </h2>
              {/* A game of another PC gets its sessions with each merge. */}
              {!game.origin_device_id && !standIn && (
                <div className="-mr-3.5 ml-auto flex flex-wrap items-center justify-end pointer-coarse:gap-y-4">
                  {awayTimer.timer?.game_id === game.id ? (
                    <Button variant="ghost" size="sm" className="text-accent" onClick={awayTimer.stop}>
                      <Square className="size-3" fill="currentColor" />
                      Stop the timer
                    </Button>
                  ) : (
                    !awayTimer.timer && (
                      <Button
                        variant="ghost"
                        size="sm"
                        className="text-faint"
                        title={`For play away from this ${DEVICE}, like on a console or a Steam Deck`}
                        onClick={() =>
                          awayTimer.start(game.id).catch((startError) => setActionError(describeError(startError)))
                        }
                      >
                        <Timer className="size-3.5" />
                        Start a timer
                      </Button>
                    )
                  )}
                  <Button variant="ghost" size="sm" className="text-faint" onClick={() => setAddingSession(true)}>
                    <Plus className="size-3.5" />
                    Add a session
                  </Button>
                </div>
              )}
            </div>
            {eventsError && (
              <Notice tone="warning" className="my-3">
                <span>Vaultime could not read why sessions of this game are flagged: {eventsError}</span>
                <Button variant="outline" size="sm" onClick={() => setEventsAttempt((count) => count + 1)}>
                  Try again
                </Button>
              </Notice>
            )}
            {sessions.length === 0 ? (
              <p className="py-3.5 text-faint">{noSessionsYet(countedHere)}</p>
            ) : (
              shown.map((session) => {
                const copies = copiesOf(session.id);
                return (
                  <SessionLine
                    key={session.id}
                    session={session}
                    events={events}
                    before={before[session.id]}
                    marks={<MarkRows marks={sessionMarks.get(session.id) ?? []} title={game.title} color={markColor} />}
                    copies={copies}
                    ownCopy={ownCopyOf(session.id)}
                    corrections={folded.corrects}
                    note={notes[session.id]}
                    copyNotes={foldedNotes(session, copies, notes)}
                    onSaveNote={(note) => saveNote(session.id, note)}
                    onCorrected={() => void refresh()}
                  />
                );
              })
            )}
            {sessions.length > GAME_RECENT_SESSIONS && (
              <button
                type="button"
                onClick={() => setShowAll((value) => !value)}
                className="mt-4 text-sm text-accent hover:text-text focus-visible:underline focus-visible:outline-none"
              >
                {showAll ? "Show recent sessions only" : showAllLines(sessions)}
              </button>
            )}
          </section>

          <EventLog events={events} />
        </div>

        <aside
          aria-label="Details"
          className="flex flex-col gap-8 border-rule px-(--gutter) pt-10 xl:border-l xl:pt-8 xl:pl-8"
        >
          <AsideSection title="Totals">
            {summary.earlier && <TotalRow label="In all" value={formatHoursMinutes(summary.totalMs)} />}
            <TotalRow label={summary.earlier ? "Tracked here" : "Runtime"} value={formatHoursMinutes(summary.runtimeMs)} />
            <TotalRow label="Active" value={formatHoursMinutes(summary.activeMs)} accent />
            <TotalRow label="Idle" value={formatHoursMinutes(summary.idleMs)} />
            <TotalRow label="Sessions" value={String(summary.sessionsCount)} />
            <TotalRow label="Suspicious" value={checking ? "Checking" : String(summary.suspiciousCount)} />
            <TotalRow label="Recovered" value={checking ? "Checking" : String(summary.recoveredCount)} />
            {!shelved.has("longest_game") && summary.longestSessionMs > 0 && (
              <TotalRow label="Longest" value={formatHoursMinutes(summary.longestSessionMs)} />
            )}
            {!shelved.has("first") && (
              <TotalRow
                label="First played"
                value={summary.firstPlayedAt ? formatCalendarDay(summary.firstPlayedAt) : "Not yet"}
              />
            )}
          </AsideSection>

          {summary.earlier && <EarlierSection earlier={summary.earlier} />}

          <CoverPicker
            gameId={gameId}
            gameTitle={game.title}
            assets={assets}
            onChanged={onAssetsChanged}
            scannable={!game.origin_device_id && Boolean(game.install_folder || game.executable_path)}
            foreign={Boolean(game.origin_device_id)}
          />

          <AsideSection title="Tracking">
            {game.origin_device_id ? (
              <ForeignGameRows game={game} />
            ) : game.launcher_source === ANDROID_LAUNCHER ? (
              <p className="text-ui text-faint">{COUNTED_ON_ANDROID}</p>
            ) : standIn ? (
              <p className="text-ui text-faint">A stand-in has no program, so Vaultime tracks nothing for it.</p>
            ) : game.executable_path ? (
              <>
                <PathText path={game.executable_path} className="block text-xs leading-relaxed text-soft" />
                {folderMatch && (
                  <p className="mt-2 text-ui text-faint">
                    {MATCHED_BY[folderMatch]} By file name only when Windows hides the path or the game runs through
                    Wine.
                  </p>
                )}
              </>
            ) : (
              <p className="text-ui text-faint">
                No program set, so this game is not tracked yet. Edit it to pick one.
              </p>
            )}
            <LinkedGameRows gameId={game.id} />
            {!game.origin_device_id && (
              <SameGameRow game={game} onLinked={(targetId) => navigate(`/library/${targetId}`)} />
            )}
            <StepsAsideRow
              game={game}
              on={stepsAside(game)}
              sessions={allSessions}
              error={steppingError}
              onChange={(next) => void setStepping(next)}
            />
            <div className="mt-4 flex flex-wrap gap-2">
              {!game.origin_device_id && (
                <Button variant="outline" size="sm" onClick={() => setEditing(game)}>
                  <Pencil className="size-3.5" />
                  Edit
                </Button>
              )}
              <Button
                ref={hideButton}
                variant="ghost"
                size="sm"
                className="text-faint"
                onClick={() => void setHidden(!game.is_hidden)}
              >
                {game.is_hidden ? <Eye className="size-3.5" /> : <EyeOff className="size-3.5" />}
                {game.is_hidden ? "Unhide" : "Hide"}
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                className="text-faint"
                aria-label="Delete"
                title="Delete"
                onClick={() => setDeleting(game)}
              >
                <Trash2 className="size-3.5" />
              </Button>
            </div>
          </AsideSection>
        </aside>
      </div>

      <EditGameDialog game={editing} onClose={() => setEditing(null)} onSaved={refresh} />
      {addingSession && (
        <AddSessionDialog
          gameId={game.id}
          gameTitle={game.title}
          steamGame={countedBySteam(game, summary.earlier?.source, links, thisDeviceId)}
          open={addingSession}
          onOpenChange={setAddingSession}
          onAdded={() => void refresh()}
        />
      )}
      <DeleteGameDialog
        game={deleting}
        onClose={() => setDeleting(null)}
        onDeleted={() => {
          navigate("/library", { replace: true });
          refresh().catch(() => {});
        }}
      />
    </div>
  );
}
