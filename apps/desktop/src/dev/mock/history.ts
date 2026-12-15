// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Previews of a merge and of Steam's playtime, and what the core keeps beside
// the sessions: notes, events, corrections and sessions added by hand.

import { DAY_MS, HOUR_MS, MINUTE_MS } from "@/lib/constants";
import { iso, now, scenario } from "@/dev/mock/scenario";
import { allSessions, counted, foldedCopies, games, type Recorded, SET_BACK_MS } from "@/dev/mock/library";
import type { EarlierPlaytime, MergePreview, Session, SessionEvent, SteamPlaytimePreview } from "@/lib/types";

export const mergePreview: MergePreview = {
  backup_path: "D:\\Backups\\Laptop\\vaultime-backup-20261003T120000Z",
  backup_created_at: iso(now - 3 * HOUR_MS),
  device_id: "laptop",
  device_name: "Laptop",
  new_sessions: 14,
  copies_here: 0,
  grown_sessions: 1,
  already_here: 37,
  newer_here: 0,
  removed_here: 0,
  running_there: 1,
  failing: 1,
  unknown_keys: false,
  first_merge: true,
  vouched_now: 0,
  own_failing: 0,
  overlapping_manual: 1,
  conflicts: [],
  games: [
    {
      game_id: "laptop-celeste",
      title: "Celeste",
      launcher_source: "steam",
      sessions: 6,
      runtime_ms: 7 * HOUR_MS,
      suggested_game_id: "game-5",
      suggested_because: "launcher",
      counts_as: null,
      counts_as_title: null,
      same_app: false,
      hidden: false,
    },
    {
      game_id: "laptop-celeste-gog",
      title: "Celeste",
      launcher_source: "gog",
      sessions: 2,
      runtime_ms: 2 * HOUR_MS,
      suggested_game_id: null,
      suggested_because: null,
      counts_as: "laptop-celeste",
      counts_as_title: "Celeste",
      same_app: false,
      hidden: false,
    },
    {
      game_id: "laptop-tunic",
      title: "TUNIC",
      launcher_source: null,
      sessions: 3,
      runtime_ms: 4 * HOUR_MS,
      suggested_game_id: null,
      suggested_because: null,
      counts_as: null,
      counts_as_title: null,
      same_app: false,
      hidden: false,
    },
  ],
};

// Steam's own count for three games. Balatro ran less on Steam than Vaultime
// tracked, so it adds nothing.
const trackedMs = (gameId: string) =>
  allSessions.filter((session) => session.game_id === gameId).reduce((sum, session) => sum + session.record_runtime_ms, 0);
export const steamPreview: SteamPlaytimePreview = {
  found: true,
  account: "Player",
  games: [
    { gameId: "game-1", minutes: 38_000 },
    { gameId: "game-2", minutes: 16_500 },
    { gameId: "game-3", minutes: 900 },
  ]
    .map(({ gameId, minutes }) => {
      const tracked = trackedMs(gameId);
      return {
        game_id: gameId,
        title: games.find((game) => game.id === gameId)?.title ?? "",
        launcher_minutes: minutes,
        tracked_before_ms: tracked,
        earlier_ms: Math.max(0, minutes * MINUTE_MS - tracked),
        last_played_at: iso(now - 400 * DAY_MS),
      };
    })
    .sort((a, b) => b.earlier_ms - a.earlier_ms),
};
export const toEarlier = (candidate: SteamPlaytimePreview["games"][number]): EarlierPlaytime => ({
  ...candidate,
  source: "steam",
  imported_at: iso(now - 2 * DAY_MS),
});

// A note, so the journal and the library show one.
const newestPlayed = allSessions.find((session) => session.ended_at_wall);
const NOTE = scenario === "fictional" ? "Through the club without tripping one alarm." : "Beat the boss on the third try.";
export const sessionNotes: Record<string, string> = newestPlayed ? { [newestPlayed.id]: NOTE } : {};
// Notes over the history, so the command palette finds some: on a game's
// newest finished session or one before it, through a linked install too.
const MORE_NOTES: [gameIndex: number, nth: number, note: string][] = [
  [0, 6, "Cleared the rooftop without one alarm. Try the side door next time."],
  [1, 0, "Docked at the relay with no fuel to spare, the station boss can wait."],
  [2, 1, "A hearts deck all the way to the last ante, then one bad hand."],
  [3, 0, "Left off at the bridge in the marsh, the lantern quest is still open."],
  [4, 2, "Gold on the coast stage. The canyon still beats me."],
  [5, 1, "Lit every lantern before the festival, the lighthouse is next."],
  [6, 0, "The bell tower boss on the third try. Not sure I like where this goes."],
];
for (const [gameIndex, nth, note] of MORE_NOTES) {
  const ids = new Set([games[gameIndex]?.id, `${games[gameIndex]?.id}-gog`]);
  const session = allSessions.filter((each) => ids.has(each.game_id) && each.ended_at_wall)[nth];
  if (session && !sessionNotes[session.id]) sessionNotes[session.id] = note;
}
// A note on a copy that folds into another line, which shows on that line.
for (const copy of Object.values(foldedCopies).flat()) sessionNotes[copy] = "Finished the lighthouse chapter on the train home.";

// Flagged and recovered sessions explain themselves, and one skipped a sleep.
export const events: SessionEvent[] = allSessions.flatMap((session, index) => {
  const event = (type: string, payload: Record<string, unknown>): SessionEvent => ({
    id: `${session.id}-${type}`,
    session_id: session.id,
    sequence: 2,
    event_type: type,
    event_time_wall: session.started_at_wall,
    event_time_monotonic: null,
    payload_json: JSON.stringify(payload),
    hash_prev: "preview",
    hash_self: "preview",
    signature: null,
  });
  if (session.integrity_status === "suspicious") {
    // The clock set back half an hour while it ran, see `trimmed`.
    const offset_ms = -SET_BACK_MS;
    return [
      event("clock_step", { step_ms: offset_ms, offset_ms }),
      event("integrity_flagged", { reason: "clock_set_back", offset_ms }),
    ];
  }
  if (session.integrity_status === "recovered") return [event("recovered", { reason: "startup_orphan_cleanup" })];
  if (index === 3) return [event("tracking_gap", { wall_gap_ms: 2 * HOUR_MS + 14 * MINUTE_MS })];
  return [];
});

/** A correction as the core writes it: the event keeps the old times and the reason. */
export function correct(
  session: Recorded,
  timing: Pick<Session, "ended_at_wall" | "record_runtime_ms" | "record_active_ms" | "record_idle_ms">,
  reason: string,
) {
  events.push({
    id: `${session.id}-corrected-${events.length}`,
    session_id: session.id,
    sequence: 3,
    event_type: "corrected",
    event_time_wall: new Date().toISOString(),
    event_time_monotonic: null,
    payload_json: JSON.stringify({
      reason,
      runtime_ms: timing.record_runtime_ms,
      previous: { ended_at_wall: session.ended_at_wall, runtime_ms: session.record_runtime_ms },
    }),
    hash_prev: "preview",
    hash_self: "preview",
    signature: null,
  });
  Object.assign(session, timing, {
    elapsed_monotonic_ms: timing.record_runtime_ms,
    integrity_status: session.integrity_status === "suspicious" ? "suspicious" : "edited",
  });
  return counted(session);
}

export function addManual(gameId: string, startedAt: string, runtimeMs: number, reason: string, launcher: string | null = null): Session {
  const start = new Date(startedAt).getTime();
  const session: Recorded = {
    id: `session-manual-${start}`,
    game_id: gameId,
    device_id: "preview",
    started_at_wall: iso(start),
    ended_at_wall: iso(start + runtimeMs),
    elapsed_monotonic_ms: runtimeMs,
    record_active_ms: runtimeMs,
    record_idle_ms: 0,
    record_runtime_ms: runtimeMs,
    integrity_status: "manual",
    closed_cleanly: true,
  };
  allSessions.push(session);
  allSessions.sort((a, b) => b.started_at_wall.localeCompare(a.started_at_wall));
  events.push({
    id: `${session.id}-added`,
    session_id: session.id,
    sequence: 1,
    event_type: "added_manually",
    event_time_wall: session.ended_at_wall ?? session.started_at_wall,
    event_time_monotonic: null,
    payload_json: JSON.stringify({
      reason,
      started_at_wall: session.started_at_wall,
      ended_at_wall: session.ended_at_wall,
      launcher,
    }),
    hash_prev: null,
    hash_self: "preview",
    signature: null,
  });
  return counted(session);
}

// One session cut short and one added by hand, so both labels show.
const leftRunning = allSessions.find(
  (session) => session.ended_at_wall && session.integrity_status === "local" && session.record_runtime_ms > 3 * HOUR_MS,
);
if (leftRunning?.ended_at_wall) {
  const end = new Date(leftRunning.ended_at_wall).getTime() - HOUR_MS;
  correct(
    leftRunning,
    {
      ended_at_wall: iso(end),
      record_runtime_ms: leftRunning.record_runtime_ms - HOUR_MS,
      record_active_ms: leftRunning.record_active_ms - Math.max(0, HOUR_MS - leftRunning.record_idle_ms),
      record_idle_ms: Math.max(0, leftRunning.record_idle_ms - HOUR_MS),
    },
    "Left it running while I cooked",
  );
}
if (scenario !== "empty" && scenario !== "unplayed") {
  addManual(games[1].id, iso(now - 2 * DAY_MS - 5 * HOUR_MS), 95 * MINUTE_MS, "On the Steam Deck");
}
