// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The lines about one session: how it reads in the journal and on game
// pages, how it goes on past midnight, and why it is flagged.

import {
  DAY_MS,
  DAYS_PER_WEEK,
  HOUR_MS,
  MINUTE_MS,
  MONTHS_PER_YEAR,
  SESSION_LEFT_RUNNING_MIN_MS,
  SESSION_LEFT_RUNNING_MIN_SHARE,
  SESSION_PAST_MIDNIGHT_MIN_MS,
  SESSION_RECORD_MIN_EARLIER,
  SESSION_RECORD_MIN_MS,
  SESSION_RETURN_MIN_MS,
  SESSION_WORDS_MINUTE_STEP_MS,
  WEEKDAY_NAME_DAYS,
  WORKING_DAYS_PER_WEEK,
} from "@/lib/constants";
import {
  earlierClockNote,
  formatClockChange,
  formatFlaggedChange,
  type LoggedEvent,
  normalizeIntegrityStatus,
  parseIntegrityPayload,
  pauseMs,
  playerReason,
  previousRuntimeMs,
  quotedReason,
} from "@/lib/integrity";
import type { Phrase } from "@/lib/sentences";
import { countsAsPlay } from "@/lib/sessions";
import { shapeOf, type SessionShape } from "@/lib/stats";
import {
  calendarDaysAgo,
  dayPartOf,
  formatDate,
  formatDayAndMonth,
  formatHoursMinutes,
  inSmallHours,
  parseVaultimeDate,
  startOfDay,
  weekdayOf,
} from "@/lib/time";
import { DEVICE } from "@/lib/platform";
import type { PlayBefore, Session } from "@/lib/types";
import { markWords, marksBetween } from "@/lib/milestones";
import { stableHash } from "@/lib/utils";
import { capitalize, DAY_PART_WORDS, numberWords } from "@/lib/words";

const NO_BREAK_SPACE = "\u00a0";

const REASON_NOTES: Record<string, string> = {
  wall_clock_moved_backwards: "The system clock moved back during it.",
  wall_clock_step_mismatch: "The system clock jumped during it.",
  wall_clock_drift_exceeded: "The system clock drifted away from real time.",
  clock_set_back: "The system clock was set back too far during it.",
  clock_set_ahead: "The system clock was set ahead too far during it.",
  monotonic_clock_jumped: "Vaultime's own clocks disagreed during it.",
  startup_orphan_cleanup: "Rebuilt after Vaultime closed without ending it.",
};

/** Why a flag or a recovery happened, with how far the clock moved in all where a clock flag says. */
function reasonNote(reason: unknown, payload: Record<string, unknown> | null): string | undefined {
  if (typeof reason !== "string") return undefined;
  const offset = typeof payload?.offset_ms === "number" ? payload.offset_ms : null;
  if ((reason === "clock_set_back" || reason === "clock_set_ahead") && offset !== null) {
    return `The system clock was set ${formatFlaggedChange(offset)} ${reason === "clock_set_back" ? "back" : "ahead"} in all during it.`;
  }
  return REASON_NOTES[reason];
}

function withArticle(word: string): string {
  return `${/^[aeiou]/i.test(word) ? "An" : "A"} ${word}`;
}

/** What a session line knows beyond the session itself. */
export interface SessionContext {
  /** Names the game, for lists that mix games. */
  gameTitle?: string;
  /**
   * What the game's play before it holds, as the core read it with the
   * session. It tells a first session, an hour mark, a return or a record
   * from a plain one.
   */
  before?: PlayBefore;
}

/** The words a session line is built from. */
interface LineWords {
  /** "evening", "late night". */
  adjective: string;
  /** "in the evening", "in the small hours". */
  adverb: string;
  /** "evening", "night". */
  noun: string;
  /** "Sunday afternoon" at the weekend, the plain noun on other days. */
  occasion: string;
  /** Rounded length, "forty-five minutes", "an hour and a half". */
  length: string;
  night: boolean;
}

/** One way to put a session: the words around the title, and the line without a title. */
type Wording = [titled: [before: string, after: string], alone: string];

const LINES: Record<SessionShape, ((words: LineWords) => Wording)[]> = {
  quick: [
    (w) => [["A quick look at ", ` ${w.adverb}`], `A quick look ${w.adverb}`],
    (w) => [["A few minutes of ", ` ${w.adverb}`], `A few minutes ${w.adverb}`],
    (w) => [[`A brief ${w.adjective} visit to `, ""], `A brief ${w.adjective} visit`],
  ],
  short: [
    (w) => {
      const line = w.night ? `A short session ${w.adverb}` : `A short ${w.adjective} session`;
      return [[`${line} in `, ""], line];
    },
    (w) => [[`${capitalize(w.length)} of `, ` ${w.adverb}`], `${capitalize(w.length)} ${w.adverb}`],
    (w) => [[`${withArticle(w.adjective)} round of `, ""], `${withArticle(w.adjective)} round`],
  ],
  plain: [
    (w) => [[`${withArticle(w.adjective)} session in `, ""], `${withArticle(w.adjective)} session`],
    (w) => [[`${capitalize(w.length)} of `, ` ${w.adverb}`], `${capitalize(w.length)} ${w.adverb}`],
    (w) => [[`${withArticle(w.occasion)} in `, ""], `${withArticle(w.occasion)} of play`],
  ],
  long: [
    (w) => [[`A long ${w.noun} in `, ""], `A long ${w.noun}`],
    (w) => [[`Most of the ${w.noun} in `, ""], `Most of the ${w.noun}`],
    (w) => [[`${capitalize(w.length)} deep in `, ""], `${capitalize(w.length)} ${w.adverb}`],
  ],
  marathon: [
    (w) => [[`A marathon ${w.noun} in `, ""], `A marathon ${w.noun}`],
    (w) => [[`The whole ${w.noun} went to `, ""], `A whole ${w.noun} of play`],
    (w) => [[`${capitalize(w.length)} of `, " in one go"], `${capitalize(w.length)} in one go`],
  ],
};

/** "forty-five minutes", "an hour and a half", "three hours", rounded for prose. */
function roundedLength(ms: number): string {
  const step = SESSION_WORDS_MINUTE_STEP_MS;
  if (ms < HOUR_MS - step / 2) {
    const minutes = (Math.max(1, Math.round(ms / step)) * step) / MINUTE_MS;
    return `${numberWords(minutes)} minutes`;
  }
  const halves = Math.round(ms / (HOUR_MS / 2));
  const hours = Math.floor(halves / 2);
  const half = halves % 2 === 1;
  if (hours === 1) return half ? "an hour and a half" : "an hour";
  return `${numberWords(hours)}${half ? " and a half" : ""} hours`;
}

/** "two weeks", "three months", "over a year". */
function awayWords(from: Date, to: Date): string {
  const months =
    (to.getFullYear() - from.getFullYear()) * MONTHS_PER_YEAR +
    to.getMonth() -
    from.getMonth() -
    (to.getDate() < from.getDate() ? 1 : 0);
  if (months >= MONTHS_PER_YEAR) {
    const years = Math.floor(months / MONTHS_PER_YEAR);
    return years === 1 ? "over a year" : `over ${numberWords(years)} years`;
  }
  if (months >= 2) return `${numberWords(months)} months`;
  const weeks = Math.floor((to.getTime() - from.getTime()) / (DAYS_PER_WEEK * DAY_MS));
  return `${numberWords(weeks)} weeks`;
}

function lineWords(session: Session): LineWords {
  const started = parseVaultimeDate(session.started_at_wall);
  const part = dayPartOf(started);
  const smallHours = inSmallHours(started);
  const words = DAY_PART_WORDS[part];
  const day = smallHours ? startOfDay(started, -1) : started;
  const weekend = weekdayOf(day) >= WORKING_DAYS_PER_WEEK;
  return {
    adjective: words.adjective,
    adverb: smallHours ? "in the small hours" : words.adverb,
    noun: words.noun,
    occasion: weekend ? `${formatDate(day, { weekday: "long" })} ${words.noun}` : words.noun,
    length: roundedLength(session.counted_runtime_ms),
    night: part === "night",
  };
}

/** Ways to put a session that stands out: a first one, a return, a record, a late night. Null for others. */
function standoutWordings(session: Session, context: SessionContext, words: LineWords): Wording[] | null {
  const { before } = context;
  if (!before) return null;
  const started = parseVaultimeDate(session.started_at_wall);
  const shape = shapeOf(session);
  const brief = shape === "quick" || shape === "short";
  const counted = session.counted_runtime_ms;

  if (before.sessions_count === 0 && before.earlier_ms < MINUTE_MS) {
    return brief
      ? [
          [["A first look at ", ""], "A first look"],
          [["First steps in ", ""], "First steps"],
        ]
      : [[[`A first ${words.noun} in `, ""], `The first ${words.noun}`]];
  }

  const playedBefore = before.counted_ms + before.earlier_ms;
  const mark = marksBetween(playedBefore, playedBefore + counted).at(-1);
  if (mark !== undefined) {
    const hours = markWords(mark);
    return [
      [["", ` passed ${hours}`], `Past ${hours}`],
      [[`Past ${hours} in `, ""], `${capitalize(hours)} reached`],
    ];
  }

  const previousEnd = before.previous_end ? parseVaultimeDate(before.previous_end) : null;
  if (previousEnd && started.getTime() - previousEnd.getTime() >= SESSION_RETURN_MIN_MS) {
    const away = awayWords(previousEnd, started);
    return [
      [["Back to ", ` after ${away}`], `Back after ${away}`],
      [["A return to ", ` after ${away}`], `A return after ${away}`],
    ];
  }

  const idleShare = counted > 0 ? session.counted_idle_ms / counted : 0;
  if (counted >= SESSION_LEFT_RUNNING_MIN_MS && idleShare >= SESSION_LEFT_RUNNING_MIN_SHARE) {
    const mostly: Wording = [["", " ran mostly on its own"], "Mostly left running"];
    // Only a long session can have stayed open through a whole part of the day.
    return brief || shape === "plain"
      ? [mostly]
      : [[["", ` stayed open through the ${words.noun}`], `Left open through the ${words.noun}`], mostly];
  }

  // Play from before Vaultime may hold a longer session, so only tracked history can set a record.
  const record =
    before.earlier_ms < MINUTE_MS &&
    before.sessions_count >= SESSION_RECORD_MIN_EARLIER &&
    counted >= SESSION_RECORD_MIN_MS &&
    before.longest_ms < counted;
  if (record) {
    return [
      [["Your longest session of ", " yet"], "Your longest session yet"],
      [[`${capitalize(words.length)} of `, ", your longest yet"], `${capitalize(words.length)}, your longest yet`],
    ];
  }

  // The wall clock end counts sleep, the runtime does not, so a session slept through is no late night.
  const ended = session.ended_at_wall
    ? Math.min(parseVaultimeDate(session.ended_at_wall).getTime(), started.getTime() + counted)
    : null;
  const midnight = startOfDay(started, 1);
  if (ended !== null && ended - midnight.getTime() >= SESSION_PAST_MIDNIGHT_MIN_MS) {
    return [
      [["Into the small hours with ", ""], "Into the small hours"],
      [["Past midnight in ", ""], "Well past midnight"],
    ];
  }

  const sameDay =
    before.previous_start !== null && parseVaultimeDate(before.previous_start).toDateString() === started.toDateString();
  if (sameDay && shape !== "long" && shape !== "marathon") {
    return [
      [["Another round of ", ""], "Another round"],
      [["Back to ", " for another go"], "Back for another go"],
    ];
  }
  return null;
}

/**
 * "A long evening", "Forty minutes in the morning", "Playing now". With a
 * title, the title is the italic part: "A long evening in *Elden Ring*". With
 * the other sessions of the game it also notes a first session, an hour mark,
 * a return, a record or a late night. The wording varies between sessions and stays the
 * same for each one.
 */
export function describeSession(session: Session, context: SessionContext = {}): Phrase {
  const title = context.gameTitle;
  if (!session.ended_at_wall) return title ? { before: "Playing ", em: title, after: " now" } : { before: "Playing now" };
  if (!countsAsPlay(session)) return title ? { before: "No play counted for ", em: title } : { before: "No play counted" };
  const words = lineWords(session);
  const options = standoutWordings(session, context, words) ?? LINES[shapeOf(session)].map((line) => line(words));
  const [[before, after], alone] = options[stableHash(session.id) % options.length];
  return title ? { before, em: title, after } : { before: alone };
}

/**
 * A line for the day a session went on to, built around two parts: the
 * title in italics and the time it began, which links back to it. "Still in
 * *Elden Ring* from [Saturday night]."
 */
export interface ContinuedPhrase {
  before: string;
  em: string;
  middle: string;
  link: string;
  after: string;
}

/** "Saturday night", "early Saturday", "3 October": when a session that went on began, seen from `day`. */
export function beganWords(started: Date, day: Date): string {
  if (Math.abs(calendarDaysAgo(started, day)) >= WEEKDAY_NAME_DAYS) {
    return formatDayAndMonth(started);
  }
  const weekday = formatDate(started, { weekday: "long" });
  const part = dayPartOf(started);
  if (inSmallHours(started)) return `early ${weekday}`;
  return `${weekday} ${DAY_PART_WORDS[part].noun}`;
}

/**
 * The line for a session on a day after the one it began on, so it reads as
 * the same session going on rather than a new one. `throughDay` is a day it
 * ran through to the end. The wording varies between sessions and stays the
 * same for each one.
 */
export function continuedPhrase(
  session: Session,
  title: string,
  day: Date,
  { throughDay = false, earlier = false }: { throughDay?: boolean; earlier?: boolean } = {},
): ContinuedPhrase {
  const link = beganWords(parseVaultimeDate(session.started_at_wall), day);
  // A day before it began holds play only once the clock was set back.
  const options: [before: string, middle: string, after: string][] = earlier
    ? [
        ["Part of ", " from ", " counts here, as the clock was set back"],
        ["", " from ", " counts here in part, as the clock was set back"],
      ]
    : !session.ended_at_wall
      ? [
          ["Still playing ", " from ", ""],
          ["", " has been running since ", ""],
        ]
      : throughDay
        ? [
            ["Still in ", " from ", ", all through the day"],
            ["", " ran on all day, open since ", ""],
          ]
        : [
            ["Still in ", " from ", ""],
            ["", ", carried on from ", ""],
          ];
  const [before, middle, after] = options[stableHash(session.id) % options.length];
  return { before, em: title, middle, link, after };
}

/** "2h 15m" kept on one line, or "Under a minute" at the start of a sentence. */
export function partAmount(ms: number, start: boolean): string {
  if (ms >= MINUTE_MS) return formatHoursMinutes(ms).replaceAll(" ", NO_BREAK_SPACE);
  return start ? "Under a minute" : "under a minute";
}

/** "2h 15m of it after midnight, counted on ", followed by the days. */
export function afterMidnightLead(laterMs: number): string {
  return `${partAmount(laterMs, true)} of it after midnight, counted on `;
}

/** "The clock was set back, so 20m of it counted on ", followed by the days before it began. */
export function setBackLead(earlierMs: number): string {
  return `The clock was set back, so ${partAmount(earlierMs, false)} of it counted on `;
}

/** "2h 15m of its 3h 35m count on this day." for a day a session went on to. */
export function continuedAmounts(partMs: number, wholeMs: number, live: boolean): string {
  return `${partAmount(partMs, true)} of its ${partAmount(wholeMs, false)}${live ? " so far" : ""} count on this day.`;
}

/**
 * "7m", or "under a minute" for a part with less, so no part that holds time
 * reads as none, "Under a minute" at the start of a sentence.
 */
export function amountOf(ms: number, start = false): string {
  if (ms <= 0 || ms >= MINUTE_MS) return formatHoursMinutes(ms);
  return start ? "Under a minute" : "under a minute";
}

/**
 * What a session counts: "1h 12m in all, 1h 05m active, 7m idle", "1h 12m,
 * all of it active" for one without idle time, "5m in all, 5m active, under
 * a minute idle", or "Under a minute" for one too short for minutes.
 */
export function sessionAmounts(session: Session): string {
  const all = formatHoursMinutes(session.counted_runtime_ms);
  if (session.counted_runtime_ms > 0 && session.counted_runtime_ms < MINUTE_MS) return partAmount(session.counted_runtime_ms, true);
  if (session.counted_runtime_ms >= MINUTE_MS) {
    if (session.counted_idle_ms === 0) return `${all}, all of it active`;
    if (session.counted_active_ms === 0) return `${all}, all of it idle`;
  }
  return [`${all} in all`, `${amountOf(session.counted_active_ms)} active`, `${amountOf(session.counted_idle_ms)} idle`].join(", ");
}

/**
 * The part of a session's record that counts with another copy of its
 * game, as a linked install or another device's copy of the same play:
 * "20m counted with the copy read on Pixel 9.", naming the device where
 * one device other than the session's own holds all of it. `nameOf` names
 * a device, null for this one, and `reads` tells a phone, whose copies are
 * read.
 */
export function countedWithCopyNote(
  session: Session,
  nameOf: (deviceId: string) => string | null,
  reads: (deviceId: string) => boolean,
): string | null {
  if (session.copy_overlap_ms <= 0) return null;
  const amount = amountOf(session.copy_overlap_ms, true);
  const holder = session.copy_overlap_device;
  if (!holder) return `${amount} counted with another copy.`;
  const name = nameOf(holder);
  const place = name === null ? `on this ${DEVICE}` : `on ${name}`;
  return `${amount} counted with the copy ${reads(holder) ? "read" : "played"} ${place}.`;
}

/** The part of a session's record set aside beside other play, "10m set aside for other play at the same time." */
export function setAsideNote(session: Session): string | null {
  if (session.set_aside_ms <= 0) return null;
  return `${amountOf(session.set_aside_ms, true)} set aside for other play at the same time.`;
}

/** How far a phone's clock was set before a session that goes on from the one before, in plain words. */
function clockSetNote(setMs: number): string {
  const amount = formatClockChange(setMs);
  return `Goes on from the session before, after the phone's clock was set ${amount} ${setMs > 0 ? "ahead" : "back"}.`;
}

/**
 * What the line of a session says of the copies of its play that count
 * nothing and fold into it, `copies`: where else Vaultime read that play,
 * and which of them a correction wrote of another. `corrects` names, by
 * such a copy, the session it corrects, see `JournalWeekPlay.corrects`.
 * `nameOf` names a device, null for this one. Another correction of the
 * first read, as one a merge brought from before a restore, is no read and
 * goes unnamed.
 */
export function copiesNote(
  session: Session,
  copies: Session[],
  nameOf: (deviceId: string) => string | null,
  corrects: Record<string, string> = {},
): string | null {
  if (copies.length === 0) return null;
  const correctsCopy = copies.some((copy) => corrects[session.id] === copy.id);
  const correctedIn = copies.some((copy) => corrects[copy.id] === session.id);
  const reads = copies.filter((copy) => corrects[session.id] !== copy.id && corrects[copy.id] === undefined);
  const own = nameOf(session.device_id);
  const places = [
    ...new Set(
      reads
        .filter((copy) => copy.device_id !== session.device_id)
        .map((copy) => {
          const name = nameOf(copy.device_id);
          if (name === null) return `on this ${DEVICE}`;
          return name === own ? `by another install on ${name}` : `on ${name}`;
        }),
    ),
  ];
  const listed = places.length > 1 ? `${places.slice(0, -1).join(", ")} and ${places.at(-1)}` : places[0];
  const again = reads.some((copy) => copy.device_id === session.device_id);
  const alsoRead = listed ? `read ${listed}${again ? " and again after a restore" : ""}` : again ? "read again after a restore" : null;
  const notes: string[] = [];
  if (correctsCopy) {
    notes.push(`Corrected from the first read of this play${alsoRead ? `, also ${alsoRead}` : ""}, counted once.`);
  } else if (alsoRead) {
    notes.push(`${listed ? `Also ${alsoRead}` : "Read again after a restore"}, counted once.`);
  }
  // A correction can rank below the read it corrects, as when it fails its check here.
  if (correctedIn) notes.push("Its correction does not count here, so this line shows the play as first read.");
  return notes.join(" ") || null;
}

/** Why a session is flagged or rebuilt, and time left out, in plain words. Null when all is normal. */
export function sessionTrustNote(session: Session, events: LoggedEvent[]): string | null {
  const notes: string[] = [];
  let gapMs = 0;
  let clockSetMs: number | null = null;
  let clockGuessed = false;

  for (const event of events) {
    if (event.session_id !== session.id) continue;
    const payload = parseIntegrityPayload(event.payload_json);
    const reason = earlierClockNote(event, true) ?? reasonNote(payload?.reason, payload);
    if ((event.event_type === "integrity_flagged" || event.event_type === "recovered") && reason) {
      if (!notes.includes(reason)) notes.push(reason);
    }
    const pause = event.event_type === "tracking_gap" ? pauseMs(payload) : null;
    if (pause !== null) gapMs += pause;
    if (event.event_type === "started" && typeof payload?.clock_set_ms === "number") {
      clockSetMs = payload.clock_set_ms;
    }
    if (payload?.clock_guessed === true) clockGuessed = true;
    const withReason = (lead: string) => `${lead}${quotedReason(playerReason(payload))}.`;
    if (event.event_type === "corrected") {
      const previousMs = previousRuntimeMs(payload);
      const before = previousMs === null ? null : formatHoursMinutes(previousMs);
      const lead =
        payload?.runtime_ms === 0
          ? before
            ? `All ${before} taken out by you`
            : "All time taken out by you"
          : before
            ? `Cut short by you from ${before}`
            : "Cut short by you";
      notes.push(withReason(lead));
    }
    if (event.event_type === "added_manually") {
      notes.push(withReason("Added by you"));
    }
  }

  const status = normalizeIntegrityStatus(session.integrity_status);
  if (notes.length === 0 && status === "suspicious") notes.push("The clock jumped or the record was changed outside Vaultime.");
  if (notes.length === 0 && status === "recovered") notes.push("Rebuilt after an unclean exit.");
  if (gapMs >= MINUTE_MS) notes.push(`${formatHoursMinutes(gapMs)} of sleep or pause left out.`);
  if (clockSetMs !== null) notes.push(clockSetNote(clockSetMs));
  if (clockGuessed) {
    notes.push("The phone's clock may have been set while Vaultime could not follow it, so this play may show twice or at another time.");
  }
  return notes.length > 0 ? notes.join(" ") : null;
}
