// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// What the core's journal, year and recent play commands answer, estimated
// from sessions alone for tests and the browser preview. The core places
// time by the session events, this spreads each session evenly over its
// span instead, and nothing steps aside here. A session whose clock was set
// back starts its span that much before it began, as its play lies there.

import {
  DAY_MS,
  DAYS_PER_WEEK,
  EARLIER_PLAYTIME_MIN_MS,
  HOUR_MS,
  HOURS_PER_DAY,
  SESSION_LONG_MAX_MS,
  SESSION_PLAIN_MAX_MS,
  SESSION_QUICK_MAX_MS,
  SESSION_SHORT_MAX_MS,
} from "@/lib/constants";
import { launcherOfGame } from "@/lib/launchers";
import { countsAsPlay, leftRunning } from "@/lib/sessions";
import { parseVaultimeDate, startOfDay, toDayKey, weekdayOf } from "@/lib/time";
import type {
  DayShare,
  Game,
  GameMilestones,
  GameStatusChange,
  GameTime,
  GameTotals,
  JournalDayPlay,
  JournalWeekPlay,
  LauncherPlay,
  LauncherTime,
  Milestone,
  MonthPlay,
  PeriodPlay,
  PlayBefore,
  PlayRun,
  PlayTotal,
  RecentPlay,
  RunPiece,
  Session,
  SideBySideGroup,
  Streak,
  StripPart,
  TopGame,
  WeekStatusChange,
  YearPlay,
} from "@/lib/types";

import { estimatePlayTotals } from "@/test/play-totals";

interface Span {
  session: Session;
  /** Where its play lies. */
  start: number;
  end: number;
  /** When it began. */
  began: number;
}

/** Where `session` played, `setBackMs` before it began once its clock was set back that far. */
function spanOf(session: Session, now: number, setBackMs = 0): Span {
  const began = parseVaultimeDate(session.started_at_wall).getTime();
  const end = session.ended_at_wall ? parseVaultimeDate(session.ended_at_wall).getTime() : now;
  return { session, start: began - setBackMs, end, began };
}

function touches({ start, end }: Span, from: number, to: number): boolean {
  if (end <= start) return start >= from && start < to;
  return Math.max(start, from) < Math.min(end, to);
}

/** The runtime of a span that falls between `from` and `to`, spread evenly. */
function runtimeWithin({ session, start, end }: Span, from: number, to: number): number {
  if (end <= start) return start >= from && start < to ? session.counted_runtime_ms : 0;
  const overlap = Math.min(end, to) - Math.max(start, from);
  return overlap > 0 ? Math.round((session.counted_runtime_ms * overlap) / (end - start)) : 0;
}

/**
 * Time with a game running between `from` and `to`, the densest session
 * counting at each moment, or of what `pick` reads from each session.
 */
function playedBetween(
  spans: Span[],
  from: number,
  to: number,
  pick: (session: Session) => number = (session) => session.counted_runtime_ms,
): number {
  const inside = spans.filter((span) => touches(span, from, to));
  const untimed = inside.filter((span) => span.end <= span.start).reduce((sum, span) => sum + pick(span.session), 0);
  const timed = inside.filter((span) => span.end > span.start);
  const bounds = [...new Set(timed.flatMap((span) => [Math.max(span.start, from), Math.min(span.end, to)]))].sort(
    (a, b) => a - b,
  );
  let played = untimed;
  for (let index = 0; index + 1 < bounds.length; index += 1) {
    const [a, b] = [bounds[index], bounds[index + 1]];
    const densities = timed
      .filter((span) => span.start <= a && span.end >= b)
      .map((span) => pick(span.session) / (span.end - span.start));
    if (densities.length > 0) played += (b - a) * Math.max(...densities);
  }
  return Math.round(played);
}

/** The time played between `from` and `to` as `bucket`, games side by side counted once, null without play. */
function periodPlay(spans: Span[], bucket: string, from: number, to: number): PeriodPlay | null {
  const played = playedBetween(spans, from, to);
  if (played <= 0) return null;
  const active = Math.min(played, playedBetween(spans, from, to, (session) => session.counted_active_ms));
  return { bucket, played_ms: played, active_ms: active, idle_ms: played - active };
}

/** The time played in each hour of the week from `from` up to `to`, the same hour of every week added up. */
function weekPlay(spans: Span[], from: number, to: number): PeriodPlay[] {
  const hours = new Set<number>();
  for (const span of spans) {
    const first = new Date(Math.max(span.start, from));
    first.setMinutes(0, 0, 0);
    for (let hour = first.getTime(); hour < Math.min(Math.max(span.end, span.start + 1), to); hour += HOUR_MS) {
      hours.add(hour);
    }
  }
  const week = new Map<string, PeriodPlay>();
  for (const hour of hours) {
    const at = new Date(hour);
    const key = `${weekdayOf(at)}-${at.getHours()}`;
    const part = periodPlay(spans, key, hour, hour + HOUR_MS);
    if (!part) continue;
    const total = week.get(key) ?? { bucket: key, played_ms: 0, active_ms: 0, idle_ms: 0 };
    total.played_ms += part.played_ms;
    total.active_ms += part.active_ms;
    total.idle_ms += part.idle_ms;
    week.set(key, total);
  }
  return [...week.values()].sort((a, b) => a.bucket.localeCompare(b.bucket));
}

/** Runs of overlapping parts with their pieces, as the core draws a strip. */
function playRuns(parts: StripPart[]): PlayRun[] {
  const sorted = [...parts].sort((a, b) => a.start_ms - b.start_ms);
  const groups: StripPart[][] = [];
  let groupEnd = 0;
  for (const part of sorted) {
    const group = groups.at(-1);
    if (group && part.start_ms < groupEnd) {
      group.push(part);
      groupEnd = Math.max(groupEnd, part.end_ms);
    } else {
      groups.push([part]);
      groupEnd = part.end_ms;
    }
  }
  return groups.map((group) => {
    const start = group[0].start_ms;
    const end = Math.max(...group.map((part) => part.end_ms));
    const order = [...new Set(group.map((part) => part.game_id))];
    const timed = group.filter((part) => part.end_ms > part.start_ms);
    const bounds = [...new Set(timed.flatMap((part) => [part.start_ms, part.end_ms]))].sort((a, b) => a - b);
    const pieces: RunPiece[] = [];
    for (let index = 0; index + 1 < bounds.length; index += 1) {
      const [a, b] = [bounds[index], bounds[index + 1]];
      const running = timed.filter((part) => part.start_ms <= a && part.end_ms >= b);
      if (running.length === 0) continue;
      const games = new Set(running.map((part) => part.game_id));
      const gameIds = order.filter((gameId) => games.has(gameId));
      const first = Math.min(...running.map((part) => part.start_ms));
      const last = Math.max(...running.map((part) => part.end_ms));
      const previous = pieces.at(-1);
      if (previous && previous.game_ids.join() === gameIds.join()) {
        previous.end_ms = b;
        previous.sessions_start_ms = Math.min(previous.sessions_start_ms, first);
        previous.sessions_end_ms = Math.max(previous.sessions_end_ms, last);
      } else {
        pieces.push({ start_ms: a, end_ms: b, game_ids: gameIds, sessions_start_ms: first, sessions_end_ms: last });
      }
    }
    if (pieces.length === 0) {
      pieces.push({ start_ms: start, end_ms: end, game_ids: order.slice(0, 1), sessions_start_ms: start, sessions_end_ms: end });
    }
    return { start_ms: start, end_ms: end, pieces };
  });
}

/** Side by side stretches grouped by the games they share. */
function sideBySide(runs: PlayRun[]): SideBySideGroup[] {
  let groups: RunPiece[][] = [];
  for (const stretch of runs.flatMap((run) => run.pieces).filter((piece) => piece.game_ids.length > 1)) {
    const sharesGame = (group: RunPiece[]) =>
      group.some((other) => other.game_ids.some((gameId) => stretch.game_ids.includes(gameId)));
    const first = groups.findIndex(sharesGame);
    if (first < 0) {
      groups.push([stretch]);
      continue;
    }
    const joined = [...groups.filter(sharesGame).flat(), stretch].sort((a, b) => a.start_ms - b.start_ms);
    groups = [...groups.slice(0, first), joined, ...groups.slice(first + 1).filter((group) => !sharesGame(group))];
  }
  return groups.map((stretches) => {
    const gameIds = [...new Set(stretches.flatMap((stretch) => stretch.game_ids))];
    const inEvery = gameIds.find((gameId) => stretches.every((stretch) => stretch.game_ids.includes(gameId)));
    return {
      game_ids: gameIds,
      alongside: gameIds.length > 2 ? (inEvery ?? null) : null,
      ms: stretches.reduce((sum, stretch) => sum + stretch.end_ms - stretch.start_ms, 0),
      most_at_once: Math.max(...stretches.map((stretch) => stretch.game_ids.length)),
    };
  });
}

/** A session cut at local midnights, in the order of the days, the first where its play lies. */
function sharesOf(span: Span): DayShare[] {
  const shares: DayShare[] = [];
  let day = startOfDay(new Date(span.start));
  do {
    const next = startOfDay(day, 1);
    if (touches(span, day.getTime(), next.getTime()) || shares.length === 0) {
      const from = Math.max(span.start, day.getTime());
      shares.push({
        day: toDayKey(day),
        start_ms: from,
        end_ms: Math.max(from, Math.min(span.end, next.getTime())),
        runtime_ms: runtimeWithin(span, day.getTime(), next.getTime()),
        from_before: shares.length > 0,
        into_next: false,
      });
    }
    day = next;
  } while (day.getTime() < span.end);
  for (const share of shares.slice(0, -1)) share.into_next = true;
  return shares;
}

function gameTimes(sessions: Session[], from: Date, to: Date, now: number): GameTime[] {
  const games = new Map<string, GameTime>();
  for (const total of estimatePlayTotals(sessions, toDayKey(from), toDayKey(to), "day", null, new Date(now))) {
    const game = games.get(total.game_id) ?? { game_id: total.game_id, runtime_ms: 0, active_ms: 0, idle_ms: 0 };
    game.runtime_ms += total.runtime_ms;
    game.active_ms += total.active_ms;
    game.idle_ms += total.idle_ms;
    games.set(total.game_id, game);
  }
  return [...games.values()].filter((game) => game.runtime_ms > 0).sort((a, b) => b.runtime_ms - a.runtime_ms);
}

/** `amount` split in proportion to `weights` in whole milliseconds that add up to it, the leftovers to the largest remainders, as the core does. */
function apportion(weights: number[], amount: number): number[] {
  const sum = weights.reduce((total, weight) => total + weight, 0);
  if (amount <= 0 || sum <= 0) return weights.map(() => 0);
  const exact = weights.map((weight) => (weight * amount) / sum);
  const parts = exact.map(Math.floor);
  let left = amount - parts.reduce((total, part) => total + part, 0);
  const order = exact
    .map((value, index) => ({ rest: value - Math.floor(value), index }))
    .sort((a, b) => b.rest - a.rest || a.index - b.index);
  for (const { index } of order) {
    if (left <= 0) break;
    parts[index] += 1;
    left -= 1;
  }
  return parts;
}

/**
 * Each game's part of the time played, the game played most first. The core
 * splits each quarter hour, this splits each day of `days` between the games
 * of `totals` the same way: active time by their active time, idle time by
 * their idle time.
 */
function splitOf(totals: PlayTotal[], days: PeriodPlay[]): GameTime[] {
  const split = new Map<string, GameTime>();
  for (const day of days) {
    const games = totals
      .filter((total) => total.bucket === day.bucket && total.runtime_ms > 0)
      .sort((a, b) => a.game_id.localeCompare(b.game_id));
    const actives = apportion(games.map((game) => game.active_ms), day.active_ms);
    const idles = apportion(games.map((game) => game.idle_ms), day.idle_ms);
    // Time neither active nor idle, or both, as the core spreads it.
    const left = day.played_ms - day.active_ms - day.idle_ms;
    const rest = apportion(games.map((game) => game.runtime_ms), Math.abs(left));
    games.forEach((game, index) => {
      const part = split.get(game.game_id) ?? { game_id: game.game_id, runtime_ms: 0, active_ms: 0, idle_ms: 0 };
      part.runtime_ms += actives[index] + idles[index] + Math.sign(left) * rest[index];
      part.active_ms += actives[index];
      part.idle_ms += idles[index];
      split.set(game.game_id, part);
    });
  }
  return [...split.values()].sort(
    (a, b) => b.active_ms - a.active_ms || b.runtime_ms - a.runtime_ms || a.game_id.localeCompare(b.game_id),
  );
}

/** The first of `split`, hidden as `games` say. */
function topGameOf(split: GameTime[], games: Game[]): TopGame | null {
  const [first] = split;
  if (!first) return null;
  return { game_id: first.game_id, hidden: games.find((game) => game.id === first.game_id)?.is_hidden ?? false };
}

/** The time played on each day from `start` up to `end`, those without play left out. */
function dayPlayOf(spans: Span[], start: Date, end: Date): PeriodPlay[] {
  const days: PeriodPlay[] = [];
  for (let day = start; day < end; day = startOfDay(day, 1)) {
    const part = periodPlay(spans, toDayKey(day), day.getTime(), startOfDay(day, 1).getTime());
    if (part) days.push(part);
  }
  return days;
}

/**
 * The status changes from `from` up to `to`, each with its game's time
 * before it and the game's earlier playtime from `earlierMs`.
 */
function statusChangesBetween(
  changes: GameStatusChange[],
  spans: Span[],
  earlierMs: Record<string, number>,
  from: number,
  to: number,
): WeekStatusChange[] {
  return changes.flatMap(({ status, ...change }) => {
    const moment = parseVaultimeDate(change.changed_at).getTime();
    if (status === "none" || moment < from || moment >= to) return [];
    const played = spans
      .filter((span) => span.session.game_id === change.game_id)
      .reduce((sum, span) => sum + runtimeWithin(span, -Infinity, moment), 0);
    return [{ ...change, status, played_before_ms: played + (earlierMs[change.game_id] ?? 0) }];
  });
}

/** Whether `one` and `other` show on one line of `copies`, the line or a copy folded into it. */
function sameLine(copies: Record<string, string[]>, one: string, other: string): boolean {
  return Object.entries(copies).some(([line, folded]) => [line, ...folded].includes(one) && [line, ...folded].includes(other));
}

/**
 * What `get_journal_week` answers for the week from the local Monday `from`,
 * with the status changes among `changes`, the earlier playtime of each
 * game in `earlierMs` and the copies of a phone's play in `folded` by the
 * line they fold into, which have no line of their own, with the session
 * each copy a correction wrote corrects in `corrects`.
 */
export function estimateJournalWeek(
  sessions: Session[],
  from: string,
  now = Date.now(),
  changes: GameStatusChange[] = [],
  earlierMs: Record<string, number> = {},
  games: Game[] = [],
  setBackMs: Record<string, number> = {},
  folded: Record<string, string[]> = {},
  corrects: Record<string, string> = {},
): JournalWeekPlay {
  const start = parseVaultimeDate(from);
  const end = startOfDay(start, DAYS_PER_WEEK);
  const spans = sessions
    .map((session) => spanOf(session, now, setBackMs[session.id]))
    .filter(
      (span) => touches(span, start.getTime(), end.getTime()) || (span.began >= start.getTime() && span.began < end.getTime()),
    );
  const inWeek = new Set(spans.map((span) => span.session.id));
  const copies = Object.fromEntries(
    Object.entries(folded)
      .filter(([line]) => inWeek.has(line))
      .map(([line, ids]) => [line, ids.filter((id) => inWeek.has(id))] as const)
      .filter(([, ids]) => ids.length > 0),
  );
  const inLines = new Set(Object.values(copies).flat());
  const counting = spans.filter((span) => countsAsPlay(span.session));
  const days: JournalDayPlay[] = [];
  for (let day = start; day < end; day = startOfDay(day, 1)) {
    const [from, to] = [day.getTime(), startOfDay(day, 1).getTime()];
    const sessionIds = spans
      .filter((span) => span.began >= from && span.began < to && !inLines.has(span.session.id))
      .sort((a, b) => a.session.started_at_wall.localeCompare(b.session.started_at_wall))
      .map((span) => span.session.id);
    const parts: StripPart[] = counting
      .filter((span) => touches(span, from, to))
      .sort((a, b) => Math.max(a.start, from) - Math.max(b.start, from) || a.start - b.start)
      .map((span) => {
        const [partStart, partEnd] = span.end <= span.start ? [span.start, span.end] : [Math.max(span.start, from), Math.min(span.end, to)];
        return {
          session_id: span.session.id,
          game_id: span.session.game_id,
          start_ms: partStart,
          end_ms: partEnd,
          open_start: partStart === from && span.start < from,
          open_end: partEnd === to && (!span.session.ended_at_wall || span.end > to),
        };
      });
    if (parts.length === 0 && sessionIds.length === 0) continue;
    const runs = playRuns(parts);
    days.push({
      day: toDayKey(day),
      played_ms: playedBetween(counting, from, to),
      session_ids: sessionIds,
      parts,
      runs,
      side_by_side: sideBySide(runs),
    });
  }
  days.reverse();
  const longest = days.reduce<JournalDayPlay | null>(
    (best, day) => (day.played_ms > (best?.played_ms ?? 0) ? day : best),
    null,
  );
  const split = splitOf(
    estimatePlayTotals(
      counting.map((span) => span.session),
      toDayKey(start),
      toDayKey(end),
      "day",
      null,
      new Date(now),
    ),
    dayPlayOf(counting, start, end),
  );
  return {
    days,
    shares: Object.fromEntries(counting.map((span) => [span.session.id, sharesOf(span)])),
    games: [...new Set([...days].reverse().flatMap((day) => day.parts.map((part) => part.game_id)))],
    played_ms: days.reduce((sum, day) => sum + day.played_ms, 0),
    split,
    top_game: topGameOf(split, games),
    sessions_count: counting.filter((span) => span.began >= start.getTime() && span.began < end.getTime()).length,
    days_played: days.filter((day) => day.played_ms > 0).length,
    longest_day: longest?.day ?? null,
    carried_over: counting.filter((span) => span.began < start.getTime() || span.began >= end.getTime()).length,
    status_changes: statusChangesBetween(
      changes,
      sessions.filter(countsAsPlay).map((session) => spanOf(session, now)),
      earlierMs,
      start.getTime(),
      end.getTime(),
    ),
    copies,
    own_copies: {},
    corrects: Object.fromEntries(Object.entries(corrects).filter(([copy, left]) => sameLine(copies, copy, left))),
    sessions: spans.map((span) => span.session),
    before: estimatePlayBefore(
      days.flatMap((day) =>
        day.session_ids.flatMap((id) => spans.filter((span) => span.session.id === id).map((span) => span.session)),
      ),
      sessions,
      earlierMs,
      now,
    ),
    first_start: sessions.reduce<string | null>(
      (first, session) => (!first || session.started_at_wall < first ? session.started_at_wall : first),
      null,
    ),
    milestones: Object.values(estimateMilestones(sessions, earlierMs, now)).flatMap((game) =>
      game.reached.filter(
        (mark) =>
          mark.session_id !== null &&
          spans.some((span) => span.session.id === mark.session_id) &&
          mark.day !== null &&
          mark.day >= toDayKey(start) &&
          mark.day < toDayKey(end),
      ),
    ),
  };
}

/**
 * What `before_lines` in the core sends for each of `lines`: what the play
 * of its game among `sessions` held before it, in the order sessions began,
 * of two that began at once the smaller id first, where their play ended
 * at the latest, an open one's now, and the game's playtime from before
 * Vaultime in `earlierMs`.
 */
export function estimatePlayBefore(
  lines: Session[],
  sessions: Session[],
  earlierMs: Record<string, number> = {},
  now = Date.now(),
): Record<string, PlayBefore> {
  const startOf = (session: Session) => parseVaultimeDate(session.started_at_wall).getTime();
  const comesBefore = (a: Session, b: Session) => startOf(a) < startOf(b) || (startOf(a) === startOf(b) && a.id < b.id);
  return Object.fromEntries(
    lines.map((line) => {
      const earlier = sessions
        .filter((other) => other.game_id === line.game_id && countsAsPlay(other) && comesBefore(other, line))
        .sort((a, b) => (comesBefore(a, b) ? -1 : 1));
      const previous = earlier.at(-1);
      const latestEnd = earlier.reduce<number | null>(
        (latest, other) => Math.max(latest ?? -Infinity, startOf(other), spanOf(other, now).end),
        null,
      );
      const before: PlayBefore = {
        sessions_count: earlier.length,
        previous_start: previous?.started_at_wall ?? null,
        previous_end: latestEnd === null ? null : new Date(latestEnd).toISOString(),
        earlier_ms: earlierMs[line.game_id] ?? 0,
      };
      return [line.id, before];
    }),
  );
}

// The hour marks of `playtime::milestones`, as the core's constants hold them.
const MARK_HOURS = [10, 25, 50, 100, 250, 500, 1000];
const MARK_STEP_HOURS = 1000;

/** The first hour mark past `playedMs`. */
function markAfter(playedMs: number): number {
  return MARK_HOURS.find((hours) => hours * HOUR_MS > playedMs) ?? (Math.floor(playedMs / (MARK_STEP_HOURS * HOUR_MS)) + 1) * MARK_STEP_HOURS;
}

/** The hour mark before `hours`, 0 before the first. */
function markBefore(hours: number): number {
  const at = MARK_HOURS.indexOf(hours);
  return at >= 0 ? (MARK_HOURS[at - 1] ?? 0) : Math.max(hours - MARK_STEP_HOURS, MARK_HOURS[MARK_HOURS.length - 1]);
}

/** Where a mark comes among those of one moment, as `MilestoneWhat::rank` in the core puts them. */
const MARK_RANK: Record<Milestone["what"]["kind"], number> = {
  first: 0,
  back: 1,
  hours: 2,
  longest_game: 3,
  longest_year: 4,
  finished: 5,
};

/** Puts `marks` in the core's order, see `sort_marks`: by day, then when each happened by `at`, then by kind. */
function sortMarks(marks: Milestone[], at: (mark: Milestone) => number): void {
  marks.sort(
    (a, b) => (a.day ?? "").localeCompare(b.day ?? "") || at(a) - at(b) || MARK_RANK[a.what.kind] - MARK_RANK[b.what.kind],
  );
}

// The rules of records and returns in `playtime::milestones`, as the core's constants hold them.
const BACK_AWAY_MIN_MS = 60 * DAY_MS;
const LAUNCH_LEAD_MS = HOUR_MS / 2;
const RECORD_MIN_EARLIER = 5;
const YEAR_RECORD_MIN_EARLIER = 20;
const RECORD_MIN_MS = 2 * HOUR_MS;

/**
 * The records among `play`, in the order it began, as `note_records` in the
 * core finds them: a settled session that is not Suspicious, one that ended
 * or that nothing adds to any more, longer than every earlier one of its
 * game, or of every game in its year, from the year after the first session
 * not added by hand and every end of playtime from before Vaultime in
 * `earlierEnds` on. A game with playtime from before Vaultime in
 * `earlierMs` has none. One left running sets none, nor is one weighed
 * against it.
 */
function recordsOf(play: Session[], earlierMs: Record<string, number>, earlierEnds: number[]): Milestone[] {
  const doubtful = (session: Session) => session.integrity_status === "suspicious";
  const ended = (session: Session) =>
    (session.ended_at_wall !== null && !session.still_running_on && !session.held_on) || Boolean(session.left_open_on);
  const settled = (session: Session) =>
    !doubtful(session) && !leftRunning(session) && ended(session) && session.counted_runtime_ms >= RECORD_MIN_MS;
  const start = (session: Session) => parseVaultimeDate(session.started_at_wall);
  const mark = (session: Session, what: Milestone["what"]): Milestone => ({
    game_id: session.game_id,
    session_id: session.id,
    day: toDayKey(start(session)),
    what,
  });
  const found: Milestone[] = [];
  const games = new Map<string, { before: number; longest: number }>();
  const years = new Map<number, { before: number; longest: number }>();
  const tracked = play.find((session) => session.integrity_status !== "manual");
  const seenFrom = tracked ? Math.max(start(tracked).getTime(), ...earlierEnds) : NaN;
  const firstYear = Number.isNaN(seenFrom) ? Infinity : new Date(seenFrom).getFullYear() + 1;
  for (const session of play) {
    const runtime = session.counted_runtime_ms;
    const game = games.get(session.game_id) ?? { before: 0, longest: 0 };
    const year = start(session).getFullYear();
    const inYear = years.get(year) ?? { before: 0, longest: 0 };
    const noEarlier = (earlierMs[session.game_id] ?? 0) < EARLIER_PLAYTIME_MIN_MS;
    if (noEarlier && game.before >= RECORD_MIN_EARLIER && runtime > game.longest && settled(session)) {
      found.push(mark(session, { kind: "longest_game", runtime_ms: runtime, beaten_ms: game.longest }));
    }
    if (year >= firstYear && inYear.before >= YEAR_RECORD_MIN_EARLIER && runtime > inYear.longest && settled(session)) {
      found.push(mark(session, { kind: "longest_year", runtime_ms: runtime, year }));
    }
    // Only sessions whose length is not in doubt count as earlier ones.
    for (const sums of doubtful(session) ? [] : [game, inYear]) {
      sums.before += 1;
      if (!leftRunning(session)) sums.longest = Math.max(sums.longest, runtime);
    }
    games.set(session.game_id, game);
    years.set(year, inYear);
  }
  return found;
}

/** The hour marks past `fromMs` up to `toMs`, the smallest first. */
function marksBetween(fromMs: number, toMs: number): number[] {
  const marks: number[] = [];
  for (let hours = markAfter(fromMs); hours * HOUR_MS <= toMs; hours = markAfter(hours * HOUR_MS)) marks.push(hours);
  return marks;
}

/**
 * What `playtime::milestones` in the core sends for the list of every
 * session: each game's marks and its next hour mark, from the sessions that
 * are play among `sessions` in the order they began, of two that began at
 * once the smaller id first, and the playtime from before Vaultime in
 * `earlierMs`. An hour mark falls on the day its session's time, spread
 * evenly over it, passed it, a record, a first session and a return on the
 * day its session began, a return measured from the latest end of the play
 * before it, where the moment the launcher last saw play in `launcherLast`
 * counts as play too for the sessions after it, unless a tracked session
 * began up to half an hour after it or ran across it. Each finished status
 * of `changes` counts the time up to it, unless the game's next change came
 * before any more play. A day's marks come in the core's order: hours, the
 * first session, returns, finishes, records.
 */
export function estimateMilestones(
  sessions: Session[],
  earlierMs: Record<string, number> = {},
  now = Date.now(),
  changes: GameStatusChange[] = [],
  launcherLast: Record<string, string | null> = {},
): Record<string, GameMilestones> {
  const startOf = (session: Session) => parseVaultimeDate(session.started_at_wall).getTime();
  const play = sessions.filter(countsAsPlay).sort((a, b) => startOf(a) - startOf(b) || (a.id < b.id ? -1 : 1));
  const startOfId = new Map(play.map((session) => [session.id, startOf(session)]));
  const games = new Set([...play.map((session) => session.game_id), ...Object.keys(earlierMs).filter((game) => earlierMs[game] > 0)]);
  const found: Record<string, GameMilestones> = {};
  // Playtime from before Vaultime may reach up to now where its launcher names no day.
  const earlierEnds = Object.keys(earlierMs)
    .filter((game) => earlierMs[game] >= EARLIER_PLAYTIME_MIN_MS)
    .map((game) => {
      const last = launcherLast[game];
      return last ? parseVaultimeDate(last).getTime() : now;
    });
  const records = recordsOf(play, earlierMs, earlierEnds);
  for (const gameId of games) {
    const earlier = earlierMs[gameId] ?? 0;
    const reached: Milestone[] = marksBetween(0, earlier).map((hours) => ({
      game_id: gameId,
      session_id: null,
      day: null,
      what: { kind: "hours", hours },
    }));
    let played = earlier;
    // Where each hour mark was passed, its session's time spread evenly over it.
    const passedAt = new Map<Milestone, number>();
    for (const session of play.filter((each) => each.game_id === gameId)) {
      for (const hours of marksBetween(played, played + session.counted_runtime_ms)) {
        const into = hours * HOUR_MS - played;
        let left = into;
        const span = spanOf(session, now);
        const shares = sharesOf(span).filter((share) => share.runtime_ms > 0);
        const share = shares.find((each) => (left -= each.runtime_ms) <= 0) ?? shares.at(-1);
        const mark: Milestone = { game_id: gameId, session_id: session.id, day: share?.day ?? toDayKey(new Date(startOf(session))), what: { kind: "hours", hours } };
        passedAt.set(mark, span.start + Math.floor(((span.end - span.start) * into) / Math.max(1, session.counted_runtime_ms)));
        reached.push(mark);
      }
      played += session.counted_runtime_ms;
    }
    const hours = markAfter(played);
    const ownPlay = play.filter((each) => each.game_id === gameId);
    const someEarlier = earlier >= EARLIER_PLAYTIME_MIN_MS;
    const dayOf = (session: Session) => toDayKey(new Date(startOf(session)));
    if (!someEarlier && ownPlay[0]) {
      reached.push({ game_id: gameId, session_id: ownPlay[0].id, day: dayOf(ownPlay[0]), what: { kind: "first" } });
    }
    const last = launcherLast[gameId];
    const launcher = someEarlier && last ? parseVaultimeDate(last).getTime() : null;
    // The launcher's moment holds unseen play, unless a tracked session is the launch it noted or ran across it.
    const seen =
      launcher !== null &&
      ownPlay.some((session) => {
        if (session.integrity_status === "manual") return false;
        const start = startOf(session);
        return start > launcher ? start - launcher <= LAUNCH_LEAD_MS : spanOf(session, now).end >= launcher;
      });
    const unseen = launcher !== null && !seen ? launcher : null;
    let latest: number | null = null;
    for (const session of ownPlay) {
      // The launcher's moment counts for the sessions after it.
      const since = Math.max(latest ?? -Infinity, unseen !== null && unseen < startOf(session) ? unseen : -Infinity);
      if (since > -Infinity && startOf(session) - since >= BACK_AWAY_MIN_MS) {
        const awaySince = new Date(since).toISOString();
        reached.push({ game_id: gameId, session_id: session.id, day: dayOf(session), what: { kind: "back", away_since: awaySince } });
      }
      latest = Math.max(latest ?? -Infinity, spanOf(session, now).end);
    }
    const spans = ownPlay.map((session) => spanOf(session, now));
    const playedBy = (moment: number) => spans.reduce((sum, span) => sum + runtimeWithin(span, -Infinity, moment), 0);
    const own = changes.filter((change) => change.game_id === gameId);
    const finishedAt = new Map<Milestone, number>();
    own.forEach((change, at) => {
      if (change.status !== "finished") return;
      const moment = parseVaultimeDate(change.changed_at).getTime();
      const counted = playedBy(moment);
      const next = own[at + 1];
      if (next && playedBy(Math.max(moment, parseVaultimeDate(next.changed_at).getTime())) <= counted) return;
      const day = toDayKey(new Date(moment));
      const mark: Milestone = { game_id: gameId, session_id: null, day, what: { kind: "finished", played_ms: counted + earlier } };
      finishedAt.set(mark, moment);
      reached.push(mark);
    });
    reached.push(...records.filter((record) => record.game_id === gameId));
    sortMarks(reached, (mark) => finishedAt.get(mark) ?? passedAt.get(mark) ?? startOfId.get(mark.session_id ?? "") ?? Number.MIN_SAFE_INTEGER);
    found[gameId] = { reached, next: { hours, from_hours: markBefore(hours), left_ms: hours * HOUR_MS - played } };
  }
  return found;
}

/** Days with play among `sessions`, by local day. */
function playedDays(sessions: Session[], now: number): Set<string> {
  const days = new Set<string>();
  for (const span of sessions.filter(countsAsPlay).map((session) => spanOf(session, now))) {
    for (let day = startOfDay(new Date(span.start)); day.getTime() <= Math.max(span.start, span.end - 1); day = startOfDay(day, 1)) {
      if (runtimeWithin(span, day.getTime(), startOfDay(day, 1).getTime()) > 0) days.add(toDayKey(day));
    }
  }
  return days;
}

/** What `get_year_play` answers for `year`, the launchers of `games` for the time by launcher. */
export function estimateYearPlay(sessions: Session[], year: number, now = Date.now(), games: Game[] = []): YearPlay {
  return estimatePlayBetween(sessions, `${year}-01-01`, `${year + 1}-01-01`, now, games, "month");
}

/**
 * What `get_month_play` answers for `month` of `year`, January as 1: the
 * month counted as a year is, the games first played in it, by the start of
 * their first session, none with playtime in `earlierMs` of at least
 * `EARLIER_PLAYTIME_MIN_MS` and none in the month the history begins in,
 * the top game's runtime by hour of the day and the first day with play.
 */
export function estimateMonthPlay(
  sessions: Session[],
  year: number,
  month: number,
  now = Date.now(),
  games: Game[] = [],
  earlierMs: Record<string, number> = {},
): MonthPlay {
  const [from, to] = [new Date(year, month - 1, 1), new Date(year, month, 1)];
  const play = estimatePlayBetween(sessions, toDayKey(from), toDayKey(to), now, games, "month");
  const firsts = new Map<string, number>();
  for (const session of sessions.filter(countsAsPlay)) {
    const start = parseVaultimeDate(session.started_at_wall).getTime();
    firsts.set(session.game_id, Math.min(firsts.get(session.game_id) ?? start, start));
  }
  const first = Math.min(...firsts.values());
  const newGames =
    Number.isFinite(first) && first < from.getTime()
      ? [...firsts]
          .filter(([gameId, at]) => at >= from.getTime() && at < to.getTime() && (earlierMs[gameId] ?? 0) < EARLIER_PLAYTIME_MIN_MS)
          .sort((a, b) => a[1] - b[1] || a[0].localeCompare(b[0]))
          .map(([game_id, at]) => ({ game_id, at: new Date(at).toISOString() }))
      : [];
  const top = play.split[0]?.game_id;
  const hours = top ? Array<number>(HOURS_PER_DAY).fill(0) : [];
  if (top) {
    for (const total of estimatePlayTotals(sessions, toDayKey(from), toDayKey(to), "hour_of_week", top, new Date(now))) {
      hours[Number(total.bucket.split("-")[1])] += total.runtime_ms;
    }
  }
  return {
    play,
    new_games: newGames,
    top_game_hours: hours,
    began_on: first >= from.getTime() && first < to.getTime() ? toDayKey(new Date(first)) : null,
  };
}

/** What `get_all_time_play` says: every day from the first session up to today. */
export function estimateAllTimePlay(sessions: Session[], now = Date.now(), games: Game[] = []): YearPlay {
  const first = sessions.reduce(
    (min, session) => Math.min(min, parseVaultimeDate(session.started_at_wall).getTime()),
    now,
  );
  return estimatePlayBetween(
    sessions,
    toDayKey(new Date(first)),
    toDayKey(startOfDay(new Date(now), 1)),
    now,
    games,
    "year",
  );
}

/**
 * Each launcher's part of the time played, the most first, so the parts add
 * up to it as the core's do. The core spreads each game's part of a quarter
 * hour over the launchers of its copies that ran then, this spreads its part
 * of the stretch by what each launcher's copies of it ran in sessions that
 * started from `from` up to `to`. Close enough for sample data.
 */
function estimateLauncherPlay(split: GameTime[], sessions: Session[], games: Game[], from: Date, to: Date): LauncherPlay[] {
  const launcherOf = new Map(games.map((game) => [game.id, launcherOfGame(game)]));
  const ran = new Map<string, Map<string | null, number>>();
  for (const session of sessions.filter(countsAsPlay)) {
    const at = parseVaultimeDate(session.started_at_wall);
    if (at < from || at >= to) continue;
    const launcher = launcherOf.get(session.recorded_game_id ?? session.game_id) ?? null;
    const byLauncher = ran.get(session.game_id) ?? new Map<string | null, number>();
    byLauncher.set(launcher, (byLauncher.get(launcher) ?? 0) + session.counted_runtime_ms);
    ran.set(session.game_id, byLauncher);
  }
  const parts = new Map<string | null, Map<string, number>>();
  for (const game of split) {
    const byLauncher = ran.get(game.game_id) ?? new Map([[launcherOf.get(game.game_id) ?? null, 1]]);
    const launchers = [...byLauncher.keys()];
    apportion([...byLauncher.values()], game.runtime_ms).forEach((ms, index) => {
      const byGame = parts.get(launchers[index]) ?? new Map<string, number>();
      byGame.set(game.game_id, (byGame.get(game.game_id) ?? 0) + ms);
      parts.set(launchers[index], byGame);
    });
  }
  return [...parts]
    .map(([launcher, byGame]) => {
      const shares = [...byGame]
        .filter(([, ms]) => ms > 0)
        .map(([game_id, runtime_ms]) => ({ game_id, runtime_ms }))
        .sort((a, b) => b.runtime_ms - a.runtime_ms);
      return { launcher, runtime_ms: shares.reduce((sum, game) => sum + game.runtime_ms, 0), games: shares };
    })
    .filter((play) => play.runtime_ms > 0)
    .sort((a, b) => b.runtime_ms - a.runtime_ms);
}

/**
 * The stats page's numbers for the local days `from` up to but not
 * including `to`, both "2026-01-01", by `period`, the months or the years.
 */
function estimatePlayBetween(
  sessions: Session[],
  from: string,
  to: string,
  now: number,
  games: Game[],
  period: "month" | "year",
): YearPlay {
  const days = playedDays(sessions, now);
  const inYear = [...days].filter((day) => day >= from && day < to).sort();
  let longest: Streak | null = null;

  let runStart = 0;
  for (let index = 0; index < inYear.length; index += 1) {
    const follows = index > 0 && toDayKey(startOfDay(parseVaultimeDate(inYear[index - 1]), 1)) === inYear[index];
    if (!follows) runStart = index;
    const length = index - runStart + 1;
    if (!longest || length > longest.days) longest = { days: length, start: inYear[runStart], end: inYear[index] };
  }
  let day = startOfDay(new Date(now));
  if (!days.has(toDayKey(day))) day = startOfDay(day, -1);
  let current = 0;
  while (days.has(toDayKey(day))) {
    current += 1;
    day = startOfDay(day, -1);
  }
  const spans = sessions.filter(countsAsPlay).map((session) => spanOf(session, now));
  const [start, end] = [parseVaultimeDate(from), parseVaultimeDate(to)];
  const dayPlay = dayPlayOf(spans, start, end);
  const periods: PeriodPlay[] = [];
  for (let at = start; at < end; ) {
    const next =
      period === "month" ? new Date(at.getFullYear(), at.getMonth() + 1, 1) : new Date(at.getFullYear() + 1, 0, 1);
    const key =
      period === "month" ? `${at.getFullYear()}-${String(at.getMonth() + 1).padStart(2, "0")}` : String(at.getFullYear());
    const part = periodPlay(spans, key, at.getTime(), Math.min(next.getTime(), end.getTime()));
    if (part) periods.push(part);
    at = next;
  }
  const sum = (pick: (part: PeriodPlay) => number) => dayPlay.reduce((total, part) => total + pick(part), 0);
  const dayGames = estimatePlayTotals(sessions, from, to, "day", null, new Date(now));
  const split = splitOf(dayGames, dayPlay);
  return {
    days: dayGames,
    played_ms: playedBetween(spans, start.getTime(), end.getTime()),
    active_ms: sum((part) => part.active_ms),
    idle_ms: sum((part) => part.idle_ms),
    played_days: dayPlay,
    periods,
    period_games: estimatePlayTotals(sessions, from, to, period, null, new Date(now)),
    week: weekPlay(spans, start.getTime(), end.getTime()),
    games: gameTimes(sessions, start, end, now),
    split,
    top_game: topGameOf(split, games),
    days_played: inYear.length,
    longest_streak: longest,
    current_streak: current,
    ...estimateSessionsBetween(sessions, start, end),
    launchers: estimateLauncherPlay(split, sessions, games, start, end),
  };
}

/** What `get_year_play` says about the sessions with play that started in `year`. */
export function estimateYearSessions(
  sessions: Session[],
  year: number,
): Pick<YearPlay, "sessions_count" | "sessions_by_game" | "longest_by_game" | "session_lengths" | "longest_session"> {
  return estimateSessionsBetween(sessions, new Date(year, 0, 1), new Date(year + 1, 0, 1));
}

function estimateSessionsBetween(
  sessions: Session[],
  from: Date,
  to: Date,
): Pick<YearPlay, "sessions_count" | "sessions_by_game" | "longest_by_game" | "session_lengths" | "longest_session"> {
  const started = sessions.filter(countsAsPlay).filter((session) => {
    const at = parseVaultimeDate(session.started_at_wall);
    return at >= from && at < to;
  });
  const byGame: Record<string, number> = {};
  const longestByGame: Record<string, number> = {};
  const lengths: YearPlay["session_lengths"] = [0, 0, 0, 0, 0];
  let longest: Session | null = null;
  for (const session of started) {
    byGame[session.game_id] = (byGame[session.game_id] ?? 0) + 1;
    const able = session.integrity_status !== "suspicious" && !leftRunning(session);
    if (able) {
      longestByGame[session.game_id] = Math.max(longestByGame[session.game_id] ?? 0, session.counted_runtime_ms);
    }
    const limits = [SESSION_QUICK_MAX_MS, SESSION_SHORT_MAX_MS, SESSION_PLAIN_MAX_MS, SESSION_LONG_MAX_MS];
    lengths[limits.filter((max) => session.counted_runtime_ms >= max).length] += 1;
    // A Suspicious session is never the longest, as its length is in doubt.
    if (able && (!longest || session.counted_runtime_ms > longest.counted_runtime_ms)) {
      longest = session;
    }
  }
  return {
    sessions_count: started.length,
    sessions_by_game: byGame,
    longest_by_game: longestByGame,
    session_lengths: lengths,
    longest_session: longest,
  };
}

/** What `list_sessions` answers for the time each launcher's copies of a game recorded. */
export function estimateLauncherTimes(sessions: Session[], games: Game[]): LauncherTime[] {
  const launcherOf = new Map(games.map((game) => [game.id, launcherOfGame(game)]));
  const times = new Map<string, LauncherTime>();
  for (const session of sessions.filter(countsAsPlay)) {
    const launcher = launcherOf.get(session.recorded_game_id ?? session.game_id) ?? null;
    const key = `${session.game_id}|${launcher}`;
    const time = times.get(key) ?? { game_id: session.game_id, launcher, runtime_ms: 0 };
    time.runtime_ms += session.counted_runtime_ms;
    times.set(key, time);
  }
  return [...times.values()];
}

/** What `list_sessions` answers for each game, trust labels of the last `recentDays` days counting as recent. */
export function estimateGameTotals(sessions: Session[], recentDays: number, now = Date.now()): GameTotals[] {
  const recentSince = now - recentDays * DAY_MS;
  const nowWall = new Date(now).toISOString();
  const byGame = new Map<string, GameTotals>();
  for (const session of sessions.filter(countsAsPlay)) {
    const total = byGame.get(session.game_id) ?? {
      game_id: session.game_id,
      runtime_ms: 0,
      active_ms: 0,
      idle_ms: 0,
      sessions_count: 0,
      longest_session_ms: 0,
      first_played_at: null,
      last_played_at: null,
      suspicious_count: 0,
      recovered_count: 0,
      recent_suspicious_count: 0,
      recent_recovered_count: 0,
    };
    total.runtime_ms += session.counted_runtime_ms;
    total.active_ms += session.counted_active_ms;
    total.idle_ms += session.counted_idle_ms;
    total.sessions_count += 1;
    // Only a settled session, one that may no longer grow and is not in doubt.
    const settled = session.ended_at_wall && !session.held_on && !session.still_running_on && session.integrity_status !== "suspicious";
    if (settled && !leftRunning(session)) {
      total.longest_session_ms = Math.max(total.longest_session_ms, session.counted_runtime_ms);
    }
    const start = session.started_at_wall;
    const ended = session.ended_at_wall ?? nowWall;
    const end = ended > start ? ended : start;
    if (!total.first_played_at || start < total.first_played_at) total.first_played_at = start;
    if (!total.last_played_at || end > total.last_played_at) total.last_played_at = end;
    const recent = parseVaultimeDate(start).getTime() >= recentSince;
    if (session.integrity_status === "suspicious") {
      total.suspicious_count += 1;
      if (recent) total.recent_suspicious_count += 1;
    }
    if (session.integrity_status === "recovered") {
      total.recovered_count += 1;
      if (recent) total.recent_recovered_count += 1;
    }
    byGame.set(session.game_id, total);
  }
  return [...byGame.values()];
}

/** What `get_recent_play` answers for the last `days` days. */
export function estimateRecentPlay(sessions: Session[], days: number, now = Date.now()): RecentPlay {
  const from = startOfDay(new Date(now), -(days - 1));
  const to = startOfDay(new Date(now), 1);
  const counting = sessions.filter(countsAsPlay);
  const spans = counting.map((session) => spanOf(session, now));
  const started = spans.filter((span) => span.start >= from.getTime()).map((span) => span.session);
  const games = gameTimes(counting, from, to, now);
  const longest = started
    .filter((session) => session.integrity_status !== "suspicious" && !leftRunning(session))
    .reduce<Session | null>((best, session) => (!best || session.counted_runtime_ms > best.counted_runtime_ms ? session : best), null);
  return {
    played_ms: playedBetween(spans, from.getTime(), to.getTime()),
    active_ms: dayPlayOf(spans, from, to).reduce((sum, day) => sum + day.active_ms, 0),
    sessions_count: started.length,
    days_count: [...playedDays(counting, now)].filter((day) => day >= toDayKey(from)).length,
    games,
    longest_session: longest,
  };
}

/** Time with a game running today. */
export function estimatePlayedToday(sessions: Session[], now = Date.now()): number {
  const spans = sessions.filter(countsAsPlay).map((session) => spanOf(session, now));
  return playedBetween(spans, startOfDay(new Date(now)).getTime(), startOfDay(new Date(now), 1).getTime());
}
