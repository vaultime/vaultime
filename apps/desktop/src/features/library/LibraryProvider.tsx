// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ACTIVE_POLL_MS,
  LIBRARY_CHANGED_EVENT,
  LIVE_TOTALS_REFRESH_MS,
  MINUTE_MS,
  TRUST_BADGE_RECENT_DAYS,
} from "@/lib/constants";
import { useSettings } from "@/features/settings/settings-context";
import { tintForTitle, tintFromArt, type GameTint } from "@/lib/game-tint";
import { compareTitles } from "@/lib/game-sort";
import { isFavorite } from "@/lib/game-metadata";
import { keepEntries, keepItems, useKept } from "@/lib/kept";
import { launcherKey, launchersOfGame } from "@/lib/launchers";
import { passedNextMark, watchNextMarks, type NextMarkWatch } from "@/lib/marks";
import { listen } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import { NOTHING_FOLDED, type FoldedCopies } from "@/lib/sessions";
import { compareTimes, toDayKey } from "@/lib/time";
import type {
  Device,
  EarlierPlaytime,
  Game,
  GameAssetView,
  GameLink,
  GameMilestones,
  GameStatus,
  PlayBefore,
  GameStatusChange,
  GameTotals,
  LauncherTime,
  Session,
  SessionList,
  SharedPlay,
} from "@/lib/types";
import * as api from "@/lib/tauri";
import { isPageVisible, usePageVisible } from "@/lib/use-page-visible";
import { describeError, logFailure } from "@/lib/utils";
import {
  ActiveContext,
  CountedAtContext,
  LibraryContext,
  MinuteContext,
  PlayedTodayContext,
  PlayingContext,
  RunningContext,
  RunningStore,
  RunningStoreContext,
  type GameLook,
  type GameSummary,
} from "./library-context";

/** Where the window loads each game's cover from, at one of its sizes. */
function urlsByGame(assets: GameAssetView[], size: "thumb_url" | "image_url"): Record<string, string> {
  return Object.fromEntries(
    assets.flatMap((asset) => {
      const url = asset[size];
      return url ? [[asset.game_id, url]] : [];
    }),
  );
}

/** A cover's tint with the colors it came from. */
interface ArtTintOf {
  key: string;
  tint: GameTint;
}

/**
 * The tints of the covers by game. A cover whose colors did not change keeps
 * its tint, so a reload does not draw every page a second time.
 */
function tintsOfCovers(assets: GameAssetView[], current: Record<string, ArtTintOf>): Record<string, ArtTintOf> {
  const next: Record<string, ArtTintOf> = {};
  for (const asset of assets) {
    if (!asset.tint) continue;
    const key = JSON.stringify(asset.tint);
    const known = current[asset.game_id];
    next[asset.game_id] = known?.key === key ? known : { key, tint: tintFromArt(asset.tint) };
  }
  const games = Object.keys(next);
  const same =
    games.length === Object.keys(current).length && games.every((gameId) => current[gameId] === next[gameId]);
  return same ? current : next;
}

/** `next`, each game's summary kept from `previous` while it holds the same, see `keepItems`. */
function keepSummaries(previous: GameSummary[], next: GameSummary[]): GameSummary[] {
  return keepItems(previous, next, (summary) => summary.game.id);
}

/** Games, sessions, covers and the live session, shared by the shell and pages. */
export function LibraryProvider({ children }: { children: ReactNode }) {
  const [games, setGames] = useState<Game[]>([]);
  const [sessions, setSessions] = useState<Session[]>([]);
  const [folded, setFolded] = useState<FoldedCopies>(NOTHING_FOLDED);
  const [before, setBefore] = useState<Record<string, PlayBefore>>({});
  const [milestones, setMilestones] = useState<Record<string, GameMilestones>>({});
  const [unchecked, setUnchecked] = useState<ReadonlySet<string>>(() => new Set());
  // Counts the loads, so the checked sessions of a load never replace those of a newer one.
  const loads = useRef(0);
  // Counts the reads of the status changes, of a load or after a status was
  // set, so a list that comes late never replaces one read after it.
  const statusReads = useRef(0);
  const [totals, setTotals] = useState<GameTotals[]>([]);
  const [launcherTimes, setLauncherTimes] = useState<LauncherTime[]>([]);
  const [earlier, setEarlier] = useState<EarlierPlaytime[]>([]);
  const [statusChanges, setStatusChanges] = useState<GameStatusChange[]>([]);
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [devices, setDevices] = useState<Device[]>([]);
  const [sharedPlay, setSharedPlay] = useState<SharedPlay[]>([]);
  const [thisDeviceId, setThisDeviceId] = useState<string | null>(null);
  const [links, setLinks] = useState<GameLink[]>([]);
  const [covers, setCovers] = useState<Record<string, string>>({});
  const [arts, setArts] = useState<Record<string, string>>({});
  const [active, setActive] = useState<Session[]>([]);
  const [running, setRunning] = useState<Session[]>([]);
  const [runningStore] = useState(() => new RunningStore());
  const [countedAt, setCountedAt] = useState<Record<string, number>>({});
  const [playedToday, setPlayedToday] = useState(0);
  const [today, setToday] = useState(() => toDayKey(new Date()));
  const [minute, setMinute] = useState(() => Math.floor(Date.now() / MINUTE_MS));
  const idleThresholdSeconds = useSettings().get(SETTINGS.idleThreshold);
  const [artTints, setArtTints] = useState<Record<string, ArtTintOf>>({});
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The revision of the library and the local day the last load started
  // from, so a poll or a change event reloads only what moved.
  const loadedRevision = useRef<number | null>(null);
  const loadedDay = useRef<string | null>(null);
  // The running sessions and their counting times at the last poll, to keep
  // the lists while they stay the same.
  const activeJson = useRef("[]");
  const runningKey = useRef("");
  const countedJson = useRef("{}");
  const pageVisible = usePageVisible();

  // The newest load, which one it overtook ends with.
  const latest = useRef<Promise<void>>(Promise.resolve());
  // How far the running games were from their next hour marks at the load.
  const markWatch = useRef<NextMarkWatch>(watchNextMarks([], {}));
  // Reads under way and when the last began, so the time of a running game
  // is read again with no read on top of another.
  const reading = useRef(0);
  const readAt = useRef(0);

  const loadLibrary = useCallback(async (load: number) => {
    // Read before the lists, so a change that lands meanwhile moves it again.
    loadedDay.current = toDayKey(new Date());
    loadedRevision.current = await api.getLibraryRevision().catch(() => null);
    const showHistory = (history: SessionList) => {
      markWatch.current = watchNextMarks(history.sessions, history.milestones);
      setSessions(history.sessions);
      setFolded({
        lines: history.copies,
        unshown: new Set(history.unshown_copies),
        own: history.own_copies,
        corrects: history.corrects,
      });
      setBefore(history.before);
      setMilestones(history.milestones);
      setTotals(history.games);
      setLauncherTimes(history.launchers);
      setUnchecked(new Set(history.unchecked));
    };
    let history: SessionList;
    const statusRead = ++statusReads.current;
    try {
      // The sessions come with the chain checks the core remembers, so the
      // pages show before every chain is checked after a start.
      const [
        nextGames,
        quick,
        assets,
        nextEarlier,
        nextChanges,
        nextNotes,
        nextDevices,
        nextShared,
        nextLinks,
        deviceId,
      ] = await Promise.all([
        api.listGames(),
        api.listSessions(TRUST_BADGE_RECENT_DAYS, false),
        api.listPreferredGameAssets(),
        api.listEarlierPlaytime(),
        api.listStatusChanges(),
        api.listSessionNotes(),
        api.listDevices(),
        api.listSharedPlay(),
        api.listGameLinks(),
        api.getDeviceId(),
      ]);
      // A newer load brings newer lists.
      if (load !== loads.current) return;
      history = quick;
      setDevices(nextDevices);
      setSharedPlay(nextShared);
      setLinks(nextLinks);
      setThisDeviceId(deviceId);
      setGames(nextGames);
      showHistory(history);
      setEarlier(nextEarlier);
      if (statusRead === statusReads.current) setStatusChanges(nextChanges);
      setNotes(Object.fromEntries(nextNotes.map((note) => [note.session_id, note.note])));
      setCovers(urlsByGame(assets, "thumb_url"));
      setArts(urlsByGame(assets, "image_url"));
      setArtTints((current) => tintsOfCovers(assets, current));
      setError(null);
    } catch (loadError) {
      if (load !== loads.current) return;
      setError(describeError(loadError));
      // The next poll tries again.
      loadedRevision.current = null;
      return;
    } finally {
      setLoaded(true);
    }
    if (history.unchecked.length === 0) return;
    // Hidden, only the window look reads the library, which needs no trust
    // labels. The first poll once the window shows loads it with them.
    if (!isPageVisible()) {
      loadedRevision.current = null;
      return;
    }
    // A load after this one brings newer sessions, so it wins.
    try {
      const checked = await api.listSessions(TRUST_BADGE_RECENT_DAYS, true);
      if (load === loads.current) showHistory(checked);
    } catch (checkError) {
      logFailure("checking the chains of the sessions")(checkError);
      // The trust labels still wait for the check, so the next poll loads again.
      if (load === loads.current) loadedRevision.current = null;
    }
  }, []);

  // While a game runs here, the core works out the totals and the marks
  // again, so the header and the totals move with its time. The sessions
  // stay, as the pages read again when they change and run their clocks.
  const loadLive = useCallback(async () => {
    const load = loads.current;
    reading.current += 1;
    readAt.current = Date.now();
    try {
      const history = await api.listSessions(TRUST_BADGE_RECENT_DAYS, true);
      // A load begun meanwhile brings everything anew.
      if (load !== loads.current) return;
      markWatch.current = watchNextMarks(history.sessions, history.milestones);
      setMilestones(history.milestones);
      setTotals(history.games);
      setLauncherTimes(history.launchers);
    } catch (liveError) {
      logFailure("reading the time of a running game again")(liveError);
    } finally {
      reading.current -= 1;
    }
  }, []);

  // A caller waits until what it changed shows, so a load a newer one
  // overtook ends once that one did.
  const refresh = useCallback(() => {
    const load = ++loads.current;
    reading.current += 1;
    readAt.current = Date.now();
    const read = loadLibrary(load).finally(() => {
      reading.current -= 1;
    });
    const loading = read.then(() => (load === loads.current ? undefined : latest.current));
    latest.current = loading;
    return loading;
  }, [loadLibrary]);

  // Polls only while the window is seen. The tracker runs in the core either way.
  useEffect(() => {
    if (!pageVisible) return;
    let cancelled = false;

    let first = true;
    function poll() {
      api
        .getActiveSessions()
        .then(({ sessions: next, played_today_ms, counted_at_ms, revision }) => {
          if (cancelled) return;
          const json = JSON.stringify(next);
          if (json !== activeJson.current) {
            activeJson.current = json;
            setActive(next);
            runningStore.set(next);
          }
          const key = next.map((session) => `${session.id}/${session.integrity_status}`).join(",");
          const runningMoved = key !== runningKey.current;
          if (runningMoved) {
            runningKey.current = key;
            setRunning(next);
          }
          setPlayedToday(played_today_ms);
          // Each clock runs on from the tick its session's times are of. A poll
          // before the next tick brings the same times, so no clock jumps back.
          const counted = JSON.stringify(counted_at_ms);
          if (counted !== countedJson.current) {
            countedJson.current = counted;
            setCountedAt(counted_at_ms);
          }
          setMinute(Math.floor(Date.now() / MINUTE_MS));
          setToday(toDayKey(new Date()));
          const shownAgain = first;
          first = false;
          // The library changed, like a session that started or ended, or a
          // day began, which moves the recent counts. A window shown while a
          // game runs takes in the totals it counted meanwhile. A session that
          // ended after the core read the revision shows in the running list
          // first, and its line would show it as just started until then. A
          // running game that reached its next hour mark brings its marks.
          if (
            revision !== loadedRevision.current ||
            runningMoved ||
            toDayKey(new Date()) !== loadedDay.current ||
            (shownAgain && next.length > 0) ||
            passedNextMark(markWatch.current, next)
          ) {
            // Once is enough until the load watches anew.
            markWatch.current = watchNextMarks([], {});
            refresh().catch(() => {});
          } else if (next.length > 0 && reading.current === 0 && Date.now() - readAt.current >= LIVE_TOTALS_REFRESH_MS) {
            loadLive().catch(() => {});
          }
        })
        .catch(() => {
          if (!cancelled && first) {
            first = false;
            refresh().catch(() => {});
          }
        });
    }

    poll();
    const timer = setInterval(poll, ACTIVE_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [refresh, loadLive, pageVisible, runningStore]);

  // The core reports changes it makes on its own, like covers found at
  // startup. A poll may have loaded them already, as when a game starts.
  useEffect(() => {
    const stop = listen(LIBRARY_CHANGED_EVENT, () => {
      api.getLibraryRevision().then(
        (revision) => {
          if (revision !== loadedRevision.current) refresh().catch(() => {});
        },
        () => refresh().catch(() => {}),
      );
    });
    return () => {
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, [refresh]);

  const artRead = loaded && error === null;

  const freshSummaries = useMemo(() => {
    const totalsByGame = new Map(totals.map((total) => [total.game_id, total]));
    // The core shows a linked install's sessions as the game it counts as.
    const checkingGames = new Set(
      sessions.filter((session) => unchecked.has(session.id)).map((session) => session.game_id),
    );
    const byGame = new Map<string, GameSummary>();
    for (const game of games) {
      // The core adds up the sessions, two installs running at once counted once.
      const total = totalsByGame.get(game.id);
      byGame.set(game.id, {
        game,
        otherTitles: [],
        favorite: isFavorite(game),
        launchers: launchersOfGame(game, links),
        launcherMs: {},
        cover: covers[game.id] ?? null,
        art: arts[game.id] ?? null,
        tint: artTints[game.id]?.tint ?? tintForTitle(game.title),
        runtimeMs: total?.runtime_ms ?? 0,
        activeMs: total?.active_ms ?? 0,
        idleMs: total?.idle_ms ?? 0,
        longestSessionMs: total?.longest_session_ms ?? 0,
        firstPlayedAt: total?.first_played_at ?? null,
        earlier: null,
        totalMs: 0,
        status: null,
        statusSince: null,
        sessionsCount: total?.sessions_count ?? 0,
        suspiciousCount: total?.suspicious_count ?? 0,
        recoveredCount: total?.recovered_count ?? 0,
        recentSuspiciousCount: total?.recent_suspicious_count ?? 0,
        recentRecoveredCount: total?.recent_recovered_count ?? 0,
        checking: checkingGames.has(game.id),
        lastPlayedAt: total?.last_played_at ?? null,
      });
    }
    for (const link of links) {
      const summary = byGame.get(link.linked_game_id);
      if (summary && link.title !== summary.game.title && !summary.otherTitles.includes(link.title)) {
        summary.otherTitles.push(link.title);
      }
    }
    for (const time of launcherTimes) {
      const summary = byGame.get(time.game_id);
      if (summary) summary.launcherMs[launcherKey(time.launcher)] = time.runtime_ms;
    }
    for (const entry of earlier) {
      const summary = byGame.get(entry.game_id);
      if (summary) summary.earlier = entry;
    }
    for (const summary of byGame.values()) {
      summary.totalMs = summary.runtimeMs + (summary.earlier?.earlier_ms ?? 0);
    }
    // Changes come oldest first, so the last one per game is its status.
    for (const change of statusChanges) {
      const summary = byGame.get(change.game_id);
      if (!summary) continue;
      summary.status = change.status === "none" ? null : change.status;
      summary.statusSince = change.status === "none" ? null : change.changed_at;
    }
    return [...byGame.values()].sort((a, b) => {
      if (a.lastPlayedAt && b.lastPlayedAt) return compareTimes(b.lastPlayedAt, a.lastPlayedAt);
      if (a.lastPlayedAt) return -1;
      if (b.lastPlayedAt) return 1;
      return compareTitles(a.game.title, b.game.title);
    });
  }, [games, totals, launcherTimes, covers, arts, artTints, earlier, statusChanges, links, sessions, unchecked]);
  // A summary stays the same object while it holds the same, so the minute
  // read of a running game's time draws again only what shows that game.
  const summaries = useKept(freshSummaries, keepSummaries);
  // What pages show of a game beside its time, the same while no game's changes.
  const freshLooks = useMemo(
    () =>
      new Map<string, GameLook>(
        summaries.map(({ game, cover, art, tint }) => [game.id, { game, cover, art, tint }]),
      ),
    [summaries],
  );
  const looks = useKept<ReadonlyMap<string, GameLook>>(freshLooks, keepEntries);

  const setStatus = useCallback(
    async (gameId: string, status: GameStatus | "none") => {
      await api.setGameStatus(gameId, status);
      const read = ++statusReads.current;
      const changes = await api.listStatusChanges();
      if (read === statusReads.current) setStatusChanges(changes);
    },
    [],
  );

  const setFavorite = useCallback(async (gameId: string, favorite: boolean) => {
    const changed = await api.setGameFavorite(gameId, favorite);
    setGames((current) => current.map((game) => (game.id === changed.id ? changed : game)));
  }, []);

  const saveNote = useCallback(async (sessionId: string, note: string) => {
    const saved = await api.setSessionNote(sessionId, note);
    setNotes((current) => {
      const next = { ...current };
      if (saved) next[sessionId] = saved.note;
      else delete next[sessionId];
      return next;
    });
  }, []);

  const visible = useMemo(() => summaries.filter((summary) => !summary.game.is_hidden), [summaries]);

  const playingKey = [...new Set(running.map((session) => session.game_id))].sort().join(",");
  const playing = useMemo(() => new Set(playingKey ? playingKey.split(",") : []), [playingKey]);

  const value = useMemo(
    () => ({
      games,
      sessions,
      folded,
      before,
      milestones,
      unchecked,
      covers,
      idleThresholdSeconds,
      summaries,
      visible,
      looks,
      statusChanges,
      notes,
      devices,
      sharedPlay,
      thisDeviceId,
      links,
      today,
      loaded,
      artRead,
      error,
      refresh,
      setStatus,
      setFavorite,
      saveNote,
    }),
    [
      games,
      sessions,
      folded,
      before,
      milestones,
      unchecked,
      covers,
      idleThresholdSeconds,
      summaries,
      visible,
      looks,
      statusChanges,
      notes,
      devices,
      sharedPlay,
      thisDeviceId,
      links,
      today,
      loaded,
      artRead,
      error,
      refresh,
      setStatus,
      setFavorite,
      saveNote,
    ],
  );

  return (
    <LibraryContext.Provider value={value}>
      <ActiveContext.Provider value={active}>
        <RunningContext.Provider value={running}>
          <RunningStoreContext.Provider value={runningStore}>
            <PlayingContext.Provider value={playing}>
              <CountedAtContext.Provider value={countedAt}>
                <MinuteContext.Provider value={minute}>
                  <PlayedTodayContext.Provider value={playedToday}>{children}</PlayedTodayContext.Provider>
                </MinuteContext.Provider>
              </CountedAtContext.Provider>
            </PlayingContext.Provider>
          </RunningStoreContext.Provider>
        </RunningContext.Provider>
      </ActiveContext.Provider>
    </LibraryContext.Provider>
  );
}
